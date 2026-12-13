use crate::panel::i18n::{message as tr_format, text as tr};
use glib::variant::{ObjectPath, ToVariant};
use gtk::{gio, glib};
use std::{collections::HashMap, time::Duration};

pub(super) const NM: &str = "org.freedesktop.NetworkManager";
pub(super) const ROOT: &str = "/org/freedesktop/NetworkManager";
pub(super) const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
pub(super) const WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const ACCESS_POINT: &str = "org.freedesktop.NetworkManager.AccessPoint";
const PROFILE: &str = "org.freedesktop.NetworkManager.Settings.Connection";
const ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const WIFI_SETTING: &str = "802-11-wireless";
const SECURITY_SETTING: &str = "802-11-wireless-security";

type Props = HashMap<String, glib::Variant>;
type Settings = HashMap<String, Props>;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Security {
    Open,
    Personal { psk: bool, sae: bool },
    EnhancedOpen,
    Other,
}

impl Security {
    fn from_flags(privacy: bool, flags: u32) -> Self {
        let psk = flags & 0x100 != 0;
        let sae = flags & 0x400 != 0;
        if psk || sae {
            Self::Personal { psk, sae }
        } else if flags & 0x1800 != 0 {
            Self::EnhancedOpen
        } else if !privacy && flags == 0 {
            Self::Open
        } else {
            Self::Other
        }
    }

    fn matches_key(self, key: Option<&str>) -> bool {
        match self {
            Self::Open => key.is_none(),
            Self::Personal { psk, sae } => {
                (psk && key == Some("wpa-psk")) || (sae && key == Some("sae"))
            }
            Self::EnhancedOpen => key == Some("owe"),
            Self::Other => matches!(
                key,
                Some("none" | "wpa-eap" | "wpa-eap-suite-b-192" | "ieee8021x")
            ),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct AccessPoint {
    pub(super) path: ObjectPath,
    ssid: Vec<u8>,
    security: Security,
    pub strength: u8,
    frequency: u32,
}

pub(super) enum Change {
    Refresh,
    Strength(u8),
}

pub(super) fn property_change(
    signal: gio::DBusSignalRef<'_>,
    current_ap: Option<&ObjectPath>,
    open: bool,
) -> Option<Change> {
    let (interface, changed, invalidated) =
        signal.parameters.get::<(String, Props, Vec<String>)>()?;
    let active = current_ap.is_some_and(|path| path.as_str() == signal.object_path);
    let fields: &[&str] = match interface.as_str() {
        NM => &["WirelessEnabled", "WirelessHardwareEnabled", "Devices"],
        DEVICE if open => &["State", "Managed", "Interface", "Ip4Config", "Ip6Config"],
        DEVICE => &["State", "Managed"],
        WIRELESS if open => &["ActiveAccessPoint", "AccessPoints", "LastScan", "Bitrate"],
        WIRELESS => &["ActiveAccessPoint"],
        ACCESS_POINT if active || open => &[
            "Strength",
            "Ssid",
            "Frequency",
            "Flags",
            "WpaFlags",
            "RsnFlags",
        ],
        "org.freedesktop.NetworkManager.IP4Config" | "org.freedesktop.NetworkManager.IP6Config"
            if open =>
        {
            &["AddressData"]
        }
        _ => return None,
    };
    if !open
        && active
        && interface == ACCESS_POINT
        && changed.len() == 1
        && invalidated.is_empty()
        && let Some(strength) = prop(&changed, "Strength")
    {
        return Some(Change::Strength(strength));
    }
    fields
        .iter()
        .any(|field| changed.contains_key(*field) || invalidated.iter().any(|key| key == field))
        .then_some(Change::Refresh)
}

impl AccessPoint {
    pub fn name(&self) -> String {
        String::from_utf8_lossy(&self.ssid)
            .chars()
            .map(|c| if c.is_control() { '�' } else { c })
            .collect()
    }

    pub fn is_secured(&self) -> bool {
        self.security != Security::Open
    }

    pub fn needs_password(&self) -> bool {
        matches!(self.security, Security::Personal { .. })
    }

    pub async fn saved_profile(
        &self,
        bus: &gio::DBusConnection,
        device: &str,
    ) -> Option<ObjectPath> {
        let device = properties(bus, device, DEVICE).await.ok()?;
        for profile in prop::<Vec<ObjectPath>>(&device, "AvailableConnections").unwrap_or_default()
        {
            let Ok(reply) = call(bus, &profile, PROFILE, "GetSettings", None).await else {
                continue;
            };
            let Some((settings,)) = reply.get::<(Settings,)>() else {
                continue;
            };
            let ssid = settings
                .get(WIFI_SETTING)
                .and_then(|props| prop::<Vec<u8>>(props, "ssid"));
            let key = settings
                .get(SECURITY_SETTING)
                .and_then(|props| prop::<String>(props, "key-mgmt"));
            if ssid.as_ref() == Some(&self.ssid) && self.security.matches_key(key.as_deref()) {
                return Some(profile);
            }
        }
        None
    }

    pub async fn activate(
        &self,
        bus: &gio::DBusConnection,
        device: &ObjectPath,
        profile: Option<ObjectPath>,
        password: Option<&str>,
    ) -> Result<(), String> {
        if let Some(profile) = profile {
            let reply = call(
                bus,
                ROOT,
                NM,
                "ActivateConnection",
                Some(&(profile, device, &self.path).to_variant()),
            )
            .await?;
            let (active,): (ObjectPath,) =
                reply.get().ok_or(tr("invalid-networkmanager-response"))?;
            return wait_active(bus, &active).await;
        }

        let wireless = Props::from([("ssid".into(), self.ssid.to_variant())]);
        let mut settings = Settings::from([(WIFI_SETTING.into(), wireless)]);
        let key = match self.security {
            Security::Open => None,
            Security::Personal { psk: true, .. } => Some("wpa-psk"),
            Security::Personal { sae: true, .. } => Some("sae"),
            Security::EnhancedOpen => Some("owe"),
            _ => return Err(tr("this-network-needs-a-configured-networkmanager-profile").into()),
        };
        if let Some(key) = key {
            let mut security = Props::from([("key-mgmt".into(), key.to_variant())]);
            if let Some(password) = password {
                security.insert("psk".into(), password.to_variant());
            }
            settings.insert(SECURITY_SETTING.into(), security);
        }
        // Persist the new profile only after activation succeeds.
        let options = Props::from([("persist".into(), "memory".to_variant())]);
        let reply = call(
            bus,
            ROOT,
            NM,
            "AddAndActivateConnection2",
            Some(&(settings, device, &self.path, options).to_variant()),
        )
        .await?;
        let (profile, active, _): (ObjectPath, ObjectPath, Props) =
            reply.get().ok_or(tr("invalid-networkmanager-response"))?;
        if let Err(error) = wait_active(bus, &active).await {
            let _ = call(bus, &profile, PROFILE, "Delete", None).await;
            return Err(error);
        }
        call(bus, &profile, PROFILE, "Save", None)
            .await
            .map_err(|_| tr("connected-the-profile-could-not-be-saved").to_owned())?;
        Ok(())
    }
}

async fn wait_active(bus: &gio::DBusConnection, active: &str) -> Result<(), String> {
    for _ in 0..30 {
        match properties(bus, active, ACTIVE).await {
            Ok(props) if prop::<u32>(&props, "State") == Some(2) => return Ok(()),
            Ok(props) if prop::<u32>(&props, "State") != Some(4) => (),
            _ => return Err(tr("could-not-connect-to-the-network").into()),
        }
        glib::timeout_future(Duration::from_secs(1)).await;
    }
    Err(tr("connection-timed-out").into())
}

#[derive(PartialEq, Eq)]
pub struct Status {
    pub enabled: bool,
    pub hardware_enabled: bool,
    pub device: Option<ObjectPath>,
    pub current: Option<AccessPoint>,
    pub networks: Vec<AccessPoint>,
    pub details: Vec<String>,
}

impl Status {
    pub async fn load(bus: &gio::DBusConnection, scan_list: bool) -> Result<Self, String> {
        let props = properties(bus, ROOT, NM).await?;
        let mut status = Self {
            enabled: prop(&props, "WirelessEnabled").unwrap_or(false),
            hardware_enabled: prop(&props, "WirelessHardwareEnabled").unwrap_or(false),
            device: None,
            current: None,
            networks: Vec::new(),
            details: Vec::new(),
        };
        let mut fallback = None;
        for path in prop::<Vec<ObjectPath>>(&props, "Devices").unwrap_or_default() {
            let Ok(device) = properties(bus, &path, DEVICE).await else {
                continue;
            };
            if prop::<u32>(&device, "DeviceType") != Some(2)
                || prop::<bool>(&device, "Managed") == Some(false)
            {
                continue;
            }
            let wireless = properties(bus, &path, WIRELESS).await?;
            if let Some(access_point) = prop::<ObjectPath>(&wireless, "ActiveAccessPoint")
                && access_point.as_str() != "/"
                && prop::<u32>(&device, "State") == Some(100)
            {
                status.current = get_access_point(bus, access_point).await;
                fallback = Some((path, wireless, device));
                break;
            }
            if fallback.is_none() {
                fallback = Some((path, wireless, device));
            }
        }
        if let Some((path, wireless, device)) = fallback {
            status.device = Some(path);
            if scan_list && status.enabled && status.hardware_enabled {
                if let Some(ap) = &status.current {
                    status.details = connection_details(bus, &device, &wireless, ap).await;
                }
                let mut unique = HashMap::<(Vec<u8>, Security), AccessPoint>::new();
                for path in prop::<Vec<ObjectPath>>(&wireless, "AccessPoints").unwrap_or_default() {
                    if let Some(ap) = get_access_point(bus, path).await {
                        let key = (ap.ssid.clone(), ap.security);
                        if unique
                            .get(&key)
                            .is_none_or(|other| other.strength < ap.strength)
                        {
                            unique.insert(key, ap);
                        }
                    }
                }
                if let Some(ap) = &status.current {
                    unique.insert((ap.ssid.clone(), ap.security), ap.clone());
                }
                status.networks = unique.into_values().collect();
                status.networks.sort_by_cached_key(|ap| {
                    (
                        status
                            .current
                            .as_ref()
                            .is_none_or(|current| current.path != ap.path),
                        std::cmp::Reverse(ap.strength),
                        ap.name(),
                        ap.path.to_string(),
                    )
                });
            }
        }
        Ok(status)
    }
}

async fn connection_details(
    bus: &gio::DBusConnection,
    device: &Props,
    wireless: &Props,
    ap: &AccessPoint,
) -> Vec<String> {
    let mut details = Vec::new();
    if let Some(adapter) = prop::<String>(device, "Interface") {
        details.push(tr_format("adapter", &[("adapter", format!("{}", adapter))]));
    }
    if ap.frequency > 0 {
        details.push(tr_format(
            "frequency-mhz",
            &[("a1", format!("{}", ap.frequency))],
        ));
    }
    if let Some(rate) = prop::<u32>(wireless, "Bitrate").filter(|&rate| rate > 0) {
        details.push(tr_format(
            "link-speed-mbit-s",
            &[("a1", format!("{:.1}", rate as f64 / 1000.0))],
        ));
    }
    for (key, interface, name) in [
        (
            "Ip4Config",
            "org.freedesktop.NetworkManager.IP4Config",
            "IPv4",
        ),
        (
            "Ip6Config",
            "org.freedesktop.NetworkManager.IP6Config",
            "IPv6",
        ),
    ] {
        let Some(path) = prop::<ObjectPath>(device, key).filter(|path| path.as_str() != "/") else {
            continue;
        };
        let Ok(props) = properties(bus, &path, interface).await else {
            continue;
        };
        for entry in prop::<Vec<Props>>(&props, "AddressData").unwrap_or_default() {
            if let Some(address) = prop::<String>(&entry, "address") {
                details.push(format!("{name} · {address}"));
            }
        }
    }
    details
}

async fn get_access_point(bus: &gio::DBusConnection, path: ObjectPath) -> Option<AccessPoint> {
    let props = properties(bus, &path, ACCESS_POINT).await.ok()?;
    let ssid = prop::<Vec<u8>>(&props, "Ssid").filter(|ssid| !ssid.is_empty())?;
    let privacy = prop::<u32>(&props, "Flags").unwrap_or(0) & 1 != 0;
    let wpa = prop::<u32>(&props, "WpaFlags").unwrap_or(0);
    let rsn = prop::<u32>(&props, "RsnFlags").unwrap_or(0);
    Some(AccessPoint {
        path,
        ssid,
        security: Security::from_flags(privacy, wpa | rsn),
        strength: prop::<u8>(&props, "Strength").unwrap_or(0),
        frequency: prop::<u32>(&props, "Frequency").unwrap_or(0),
    })
}

pub async fn set_radio(bus: &gio::DBusConnection, enabled: bool) -> Result<(), String> {
    call(
        bus,
        ROOT,
        PROPERTIES,
        "Set",
        Some(&(NM, "WirelessEnabled", enabled.to_variant()).to_variant()),
    )
    .await?;
    Ok(())
}

pub async fn request_scan(bus: &gio::DBusConnection, device: &str) -> Result<(), String> {
    call(
        bus,
        device,
        WIRELESS,
        "RequestScan",
        Some(&(Props::new(),).to_variant()),
    )
    .await?;
    Ok(())
}

pub async fn disconnect(bus: &gio::DBusConnection, device: &str) -> Result<(), String> {
    call(bus, device, DEVICE, "Disconnect", None).await?;
    Ok(())
}

async fn properties(
    bus: &gio::DBusConnection,
    path: &str,
    interface: &str,
) -> Result<Props, String> {
    let reply = call(
        bus,
        path,
        PROPERTIES,
        "GetAll",
        Some(&(interface,).to_variant()),
    )
    .await?;
    reply
        .get::<(Props,)>()
        .map(|(props,)| props)
        .ok_or_else(|| tr("invalid-networkmanager-response").into())
}

fn prop<T: glib::variant::FromVariant>(props: &Props, name: &str) -> Option<T> {
    props.get(name)?.get()
}

async fn call(
    bus: &gio::DBusConnection,
    path: &str,
    interface: &str,
    method: &str,
    params: Option<&glib::Variant>,
) -> Result<glib::Variant, String> {
    bus.call_future(
        Some(NM),
        path,
        interface,
        method,
        params,
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        3500,
    )
    .await
    .map_err(|error| error.message().to_string())
}
