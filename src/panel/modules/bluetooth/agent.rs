use super::bluez::{self, Device};
use crate::panel::i18n::{message as tr_format, text as tr};
use glib::variant::{ObjectPath, ToVariant};
use gtk::{gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const PATH: &str = "/org/labwc_panel/BluetoothAgent";
const MANAGER: &str = "/org/bluez";
const AGENT: &str = "org.bluez.Agent1";
const INTERFACE: &str = r#"
<node>
  <interface name="org.bluez.Agent1">
    <method name="Release"/>
    <method name="Cancel"/>
    <method name="RequestPinCode"><arg type="o" direction="in"/><arg type="s" direction="out"/></method>
    <method name="DisplayPinCode"><arg type="o" direction="in"/><arg type="s" direction="in"/></method>
    <method name="RequestPasskey"><arg type="o" direction="in"/><arg type="u" direction="out"/></method>
    <method name="DisplayPasskey"><arg type="o" direction="in"/><arg type="u" direction="in"/><arg type="q" direction="in"/></method>
    <method name="RequestConfirmation"><arg type="o" direction="in"/><arg type="u" direction="in"/></method>
    <method name="RequestAuthorization"><arg type="o" direction="in"/></method>
    <method name="AuthorizeService"><arg type="o" direction="in"/><arg type="s" direction="in"/></method>
  </interface>
</node>"#;

#[derive(Clone, Copy)]
enum Answer {
    Confirm,
    Pin,
    Passkey,
}

pub struct Pairing {
    box_: gtk::Box,
    message: gtk::Label,
    entry: gtk::Entry,
    accept: gtk::Button,
    pending: RefCell<Option<(Answer, gio::DBusMethodInvocation)>>,
    allowed: Cell<bool>,
    target: RefCell<Option<(gio::DBusConnection, String, ObjectPath)>>,
}

impl Pairing {
    pub fn new(body: &gtk::Box) -> Rc<Self> {
        let box_ = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let message = super::label();
        let entry = gtk::Entry::new();
        entry.set_max_length(16);
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let cancel = gtk::Button::with_label(tr("cancel"));
        let accept = gtk::Button::with_label(tr("confirm"));
        actions.append(&cancel);
        actions.append(&accept);
        box_.append(&message);
        box_.append(&entry);
        box_.append(&actions);
        box_.set_visible(false);
        body.append(&box_);
        let agent = Rc::new(Self {
            box_,
            message,
            entry,
            accept,
            pending: RefCell::new(None),
            allowed: Cell::new(false),
            target: RefCell::new(None),
        });
        let weak = Rc::downgrade(&agent);
        agent.accept.connect_clicked(move |_| {
            if let Some(agent) = weak.upgrade() {
                agent.submit();
            }
        });
        let weak = Rc::downgrade(&agent);
        agent.entry.connect_activate(move |_| {
            if let Some(agent) = weak.upgrade() {
                agent.submit();
            }
        });
        let weak = Rc::downgrade(&agent);
        cancel.connect_clicked(move |_| {
            if let Some(agent) = weak.upgrade() {
                agent.cancel();
            }
        });
        agent
    }

    fn submit(&self) {
        let Some((answer, _)) = self.pending.borrow().as_ref().cloned() else {
            return;
        };
        let text = self.entry.text();
        let result = match answer {
            Answer::Confirm => Some(().to_variant()),
            Answer::Pin if !text.is_empty() && text.len() <= 16 => {
                Some((text.as_str(),).to_variant())
            }
            Answer::Passkey
                if !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()) =>
            {
                text.parse::<u32>()
                    .ok()
                    .filter(|number| *number <= 999_999)
                    .map(|number| (number,).to_variant())
            }
            _ => None,
        };
        if let Some(result) = result {
            if let Some((_, invocation)) = self.pending.take() {
                invocation.return_value(Some(&result));
            }
            self.clear();
        } else {
            self.entry.add_css_class("error");
            self.entry.grab_focus();
        }
    }

    fn clear(&self) {
        if let Some((_, invocation)) = self.pending.take() {
            invocation.return_dbus_error("org.bluez.Error.Canceled", "Pairing canceled");
        }
        self.entry.set_text("");
        self.entry.remove_css_class("error");
        self.box_.set_visible(false);
    }

    pub fn cancel(&self) {
        self.allowed.set(false);
        self.clear();
        if let Some((bus, owner, path)) = self.target.take() {
            glib::MainContext::default().spawn_local(async move {
                let _ = bluez::call(
                    &bus,
                    &owner,
                    &path,
                    bluez::DEVICE,
                    "CancelPairing",
                    None,
                    4000,
                )
                .await;
            });
        }
    }

    pub fn prepare(&self) {
        self.allowed.set(true);
    }

    fn callback(
        &self,
        method: &str,
        device: &Device,
        parameters: &glib::Variant,
        invocation: gio::DBusMethodInvocation,
    ) {
        if matches!(method, "Cancel" | "Release") {
            self.clear();
            invocation.return_value(None);
            return;
        }
        if !self.allowed.get() || parameters.child_get::<ObjectPath>(0) != device.path {
            invocation.return_dbus_error("org.bluez.Error.Rejected", "Pairing not requested");
            return;
        }
        let (message, answer) = match method {
            "RequestPinCode" => (
                tr_format("enter-the-pin-for", &[("a1", format!("{}", device.name))]),
                Some(Answer::Pin),
            ),
            "RequestPasskey" => (
                tr_format(
                    "enter-the-numeric-code-for-up-to-6-digits",
                    &[("a1", format!("{}", device.name))],
                ),
                Some(Answer::Passkey),
            ),
            "RequestConfirmation" => (
                tr_format(
                    "confirm-that-shows-the-code",
                    &[
                        ("a1", format!("{}", device.name)),
                        ("a2", format!("{:06}", parameters.child_get::<u32>(1))),
                    ],
                ),
                Some(Answer::Confirm),
            ),
            "RequestAuthorization" => (
                tr_format("pair-the-device", &[("a1", format!("{}", device.name))]),
                Some(Answer::Confirm),
            ),
            "DisplayPinCode" => (
                tr_format(
                    "enter-code-on",
                    &[
                        ("a1", format!("{}", parameters.child_get::<String>(1))),
                        ("a2", format!("{}", device.name)),
                    ],
                ),
                None,
            ),
            "DisplayPasskey" => (
                tr_format(
                    "enter-code-on-and-press-enter",
                    &[
                        ("a1", format!("{:06}", parameters.child_get::<u32>(1))),
                        ("a2", format!("{}", device.name)),
                    ],
                ),
                None,
            ),
            _ => {
                invocation.return_dbus_error("org.bluez.Error.Rejected", "Request not supported");
                return;
            }
        };
        self.clear();
        self.message.set_text(&message);
        let input = matches!(answer, Some(Answer::Pin | Answer::Passkey));
        self.entry.set_visible(input);
        self.entry
            .set_input_purpose(if matches!(answer, Some(Answer::Passkey)) {
                gtk::InputPurpose::Digits
            } else {
                gtk::InputPurpose::FreeForm
            });
        self.accept.set_visible(answer.is_some());
        self.box_.set_visible(true);
        if let Some(answer) = answer {
            self.pending.replace(Some((answer, invocation)));
            if input {
                self.entry.grab_focus();
            }
        } else {
            invocation.return_value(None);
        }
    }

    pub async fn pair(
        self: &Rc<Self>,
        bus: &gio::DBusConnection,
        device: Device,
    ) -> Result<(), glib::Error> {
        let owner = bluez::owner(bus).await?;
        let info = gio::DBusNodeInfo::for_xml(INTERFACE)?
            .lookup_interface(AGENT)
            .expect("Bluetooth agent interface");
        let path = ObjectPath::try_from(PATH).expect("Bluetooth agent path");
        let weak = Rc::downgrade(self);
        let sender = owner.clone();
        let target = device.clone();
        let registration = bus
            .register_object(PATH, &info)
            .method_call(move |_, name, _, _, method, parameters, invocation| {
                if name == Some(sender.as_str())
                    && let Some(agent) = weak.upgrade()
                {
                    agent.callback(method, &target, &parameters, invocation);
                } else {
                    invocation.return_dbus_error("org.bluez.Error.Rejected", "Unexpected sender");
                }
            })
            .build()?;
        let mut result = bluez::call(
            bus,
            &owner,
            MANAGER,
            bluez::AGENTS,
            "RegisterAgent",
            Some(&(path.clone(), "KeyboardDisplay").to_variant()),
            4000,
        )
        .await;
        if result.is_ok() {
            if self.allowed.get() {
                self.target
                    .replace(Some((bus.clone(), owner.clone(), device.path.clone())));
                result = bluez::call(
                    bus,
                    &owner,
                    &device.path,
                    bluez::DEVICE,
                    "Pair",
                    None,
                    60000,
                )
                .await;
                self.target.take();
            }
            let _ = bluez::call(
                bus,
                &owner,
                MANAGER,
                bluez::AGENTS,
                "UnregisterAgent",
                Some(&(path,).to_variant()),
                4000,
            )
            .await;
        }
        let _ = bus.unregister_object(registration);
        self.clear();
        self.allowed.set(false);
        result.map(|_| ())
    }
}

impl Drop for Pairing {
    fn drop(&mut self) {
        self.cancel();
    }
}
