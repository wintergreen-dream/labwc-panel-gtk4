use crate::panel::i18n::text as tr;
use glib::variant::{FromVariant, ObjectPath, ToVariant};
use gtk::{gio, glib};
use std::collections::BTreeMap;

pub const SERVICE: &str = "org.bluez";
pub const OBJECTS: &str = "org.freedesktop.DBus.ObjectManager";
pub const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
pub const DBUS: &str = "org.freedesktop.DBus";
pub const DBUS_PATH: &str = "/org/freedesktop/DBus";
pub const ADAPTER: &str = "org.bluez.Adapter1";
pub const DEVICE: &str = "org.bluez.Device1";
pub const AGENTS: &str = "org.bluez.AgentManager1";

type Props = BTreeMap<String, glib::Variant>;
type Interfaces = BTreeMap<String, Props>;

#[derive(Clone, PartialEq, Eq)]
pub struct Adapter {
    pub path: ObjectPath,
    pub powered: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Device {
    pub path: ObjectPath,
    pub name: String,
    pub paired: bool,
    pub connected: bool,
}

#[derive(PartialEq, Eq)]
pub enum Status {
    Unavailable,
    MissingAdapter,
    Ready(Adapter, Vec<Device>),
}

fn get<T: FromVariant>(props: &Props, key: &str) -> Option<T> {
    props.get(key).and_then(glib::Variant::get)
}

pub async fn status(bus: &gio::DBusConnection) -> Status {
    let Ok(reply) = call(bus, SERVICE, "/", OBJECTS, "GetManagedObjects", None, 4000).await else {
        return Status::Unavailable;
    };
    let Some((objects,)) = reply.get::<(BTreeMap<ObjectPath, Interfaces>,)>() else {
        return Status::Unavailable;
    };
    let Some((path, props)) = objects
        .iter()
        .find_map(|(path, interfaces)| Some((path, interfaces.get(ADAPTER)?)))
    else {
        return Status::MissingAdapter;
    };
    let adapter = Adapter {
        path: path.clone(),
        powered: get(props, "Powered").unwrap_or(false),
    };
    let mut devices = objects
        .into_iter()
        .filter_map(|(path, interfaces)| {
            let props = interfaces.get(DEVICE)?;
            if get::<ObjectPath>(props, "Adapter").as_ref() != Some(&adapter.path) {
                return None;
            }
            let name = get::<String>(props, "Alias")
                .filter(|name| !name.is_empty())
                .or_else(|| get(props, "Address"))?;
            Some(Device {
                path,
                name: name
                    .chars()
                    .map(|c| if c.is_control() { '�' } else { c })
                    .collect(),
                paired: get(props, "Paired").unwrap_or(false),
                connected: get(props, "Connected").unwrap_or(false),
            })
        })
        .collect::<Vec<_>>();
    devices.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then(b.paired.cmp(&a.paired))
            .then(a.name.cmp(&b.name))
            .then(a.path.cmp(&b.path))
    });
    Status::Ready(adapter, devices)
}

pub fn properties_changed(parameters: &glib::Variant, show_devices: bool, connected: bool) -> bool {
    let Some((interface, changed, invalidated)) = parameters.get::<(String, Props, Vec<String>)>()
    else {
        return false;
    };
    let fields: &[&str] = match interface.as_str() {
        ADAPTER => &["Powered"],
        DEVICE if show_devices => &["Alias", "Connected", "Paired"],
        DEVICE if connected => &["Alias", "Connected"],
        DEVICE => &["Connected"],
        _ => return false,
    };
    fields
        .iter()
        .any(|&key| changed.contains_key(key) || invalidated.iter().any(|field| field == key))
}

pub fn objects_changed(
    signal: gio::DBusSignalRef<'_>,
    show_devices: bool,
    known: impl Fn(&str) -> bool,
) -> bool {
    match signal.signal_name {
        "InterfacesAdded" => signal
            .parameters
            .get::<(ObjectPath, Interfaces)>()
            .is_some_and(|(_, interfaces)| {
                interfaces.contains_key(ADAPTER)
                    || interfaces.get(DEVICE).is_some_and(|props| {
                        show_devices || get::<bool>(props, "Connected") == Some(true)
                    })
            }),
        "InterfacesRemoved" => signal
            .parameters
            .get::<(ObjectPath, Vec<String>)>()
            .is_some_and(|(path, interfaces)| {
                interfaces.iter().any(|interface| {
                    interface == ADAPTER || (interface == DEVICE && (show_devices || known(&path)))
                })
            }),
        _ => false,
    }
}

pub async fn owner(bus: &gio::DBusConnection) -> Result<String, glib::Error> {
    let reply = call(
        bus,
        DBUS,
        DBUS_PATH,
        DBUS,
        "GetNameOwner",
        Some(&(SERVICE,).to_variant()),
        4000,
    )
    .await?;
    Ok(reply.child_get(0))
}

pub async fn call(
    bus: &gio::DBusConnection,
    service: &str,
    path: &str,
    interface: &str,
    method: &str,
    parameters: Option<&glib::Variant>,
    timeout: i32,
) -> Result<glib::Variant, glib::Error> {
    bus.call_future(
        Some(service),
        path,
        interface,
        method,
        parameters,
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        timeout,
    )
    .await
}

pub async fn stop_scan(bus: &gio::DBusConnection, owner: &str, path: &str) {
    let _ = call(bus, owner, path, ADAPTER, "StopDiscovery", None, 4000).await;
}

pub fn error_message(error: &glib::Error) -> &str {
    match gio::DBusError::remote_error(error).as_deref() {
        Some("org.bluez.Error.NotReady") => tr("adapter-not-ready-check-whether-bluetooth-is-on"),
        Some("org.bluez.Error.AuthenticationCanceled") => tr("pairing-canceled"),
        Some("org.bluez.Error.AuthenticationFailed" | "org.bluez.Error.AuthenticationRejected") => {
            tr("the-device-rejected-pairing-check-the-code-and-try")
        }
        Some("org.bluez.Error.AuthenticationTimeout" | "org.freedesktop.DBus.Error.NoReply") => {
            tr("the-device-did-not-respond-in-time")
        }
        Some("org.bluez.Error.NotAuthorized" | "org.freedesktop.DBus.Error.AccessDenied") => {
            tr("the-system-denied-the-bluetooth-action")
        }
        _ => error.message(),
    }
}
