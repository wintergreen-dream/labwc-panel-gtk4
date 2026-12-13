use crate::panel::i18n::{message as tr_format, text as tr};
mod agent;
mod bluez;

use super::{button, popup_body, popup_heading};
use crate::panel::{keyboard_popover_toggle, popover, suppress_tooltip};
use agent::Pairing;
use bluez::{Adapter, Device, Status};
use glib::variant::{ObjectPath, ToVariant};
use gtk::{gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

struct Discovery {
    owner: String,
    path: ObjectPath,
    timer: glib::SourceId,
}

enum Action {
    Power(Adapter),
    StartScan(ObjectPath),
    Connect(Device),
    Disconnect(Device),
    Pair(Device),
}

pub struct Bluetooth {
    control: gtk::Button,
    icon: gtk::Image,
    popup: glib::WeakRef<gtk::Popover>,
    status_label: gtk::Label,
    message: gtk::Label,
    radio: gtk::Button,
    scan: gtk::Button,
    devices: gtk::ScrolledWindow,
    list: gtk::ListBox,
    pairing: Rc<Pairing>,
    status: RefCell<Option<Status>>,
    bus: RefCell<Option<gio::DBusConnection>>,
    subscriptions: RefCell<Vec<gio::SignalSubscription>>,
    refresh_pending: Cell<bool>,
    event_pending: Cell<bool>,
    refresh_running: Cell<bool>,
    busy: Cell<bool>,
    discovery: RefCell<Option<Discovery>>,
}

fn label() -> gtk::Label {
    let label = gtk::Label::new(None);
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_max_width_chars(36);
    label
}

pub fn start(win: &gtk::Window, height: i32) -> (gtk::Button, Rc<Bluetooth>) {
    let (control, icon) = button(
        height,
        "bluetooth",
        "bluetooth-disabled-symbolic",
        "Bluetooth",
    );
    let popup = popover(&control);
    popup.set_widget_name("labwc-bluetooth");
    suppress_tooltip(&control, &popup);

    let body = popup_body(&popup);
    body.set_size_request(300, -1);
    body.append(&popup_heading("Bluetooth"));
    let status_label = label();
    status_label.set_text(tr("checking-bluetooth"));
    body.append(&status_label);

    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let radio = gtk::Button::with_label(tr("enable"));
    let scan = gtk::Button::with_label(tr("find-devices"));
    radio.set_hexpand(true);
    scan.set_hexpand(true);
    actions.append(&radio);
    actions.append(&scan);
    body.append(&actions);

    let pairing = Pairing::new(&body);
    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::None);
    let devices = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .min_content_height(44)
        .max_content_height(235)
        .propagate_natural_height(true)
        .child(&list)
        .build();
    body.append(&devices);
    let message = label();
    message.set_visible(false);
    body.append(&message);

    let module = Rc::new(Bluetooth {
        control: control.clone(),
        icon,
        popup: popup.downgrade(),
        status_label,
        message,
        radio,
        scan,
        devices,
        list,
        pairing,
        status: RefCell::new(None),
        bus: RefCell::new(None),
        subscriptions: RefCell::new(Vec::new()),
        refresh_pending: Cell::new(false),
        event_pending: Cell::new(false),
        refresh_running: Cell::new(false),
        busy: Cell::new(false),
        discovery: RefCell::new(None),
    });
    let toggle = keyboard_popover_toggle(win, &popup);
    control.connect_clicked(move |_| toggle());
    let weak = Rc::downgrade(&module);
    popup.connect_show(move |_| {
        if let Some(module) = weak.upgrade() {
            if !module.busy.get() {
                module.show_message(None);
            }
            module.refresh();
        }
    });
    let weak = Rc::downgrade(&module);
    popup.connect_hide(move |_| {
        if let Some(module) = weak.upgrade() {
            module.pairing.cancel();
            module.stop_scan();
        }
    });
    let weak = Rc::downgrade(&module);
    module.radio.connect_clicked(move |_| {
        if let Some(module) = weak.upgrade()
            && let Some(adapter) = module.adapter()
        {
            module.run(Action::Power(adapter));
        }
    });
    let weak = Rc::downgrade(&module);
    module.scan.connect_clicked(move |_| {
        if let Some(module) = weak.upgrade() {
            if module.discovery.borrow().is_some() {
                module.stop_scan();
            } else if let Some(adapter) = module.adapter() {
                module.run(Action::StartScan(adapter.path));
            }
        }
    });
    module.update_controls();
    module.refresh();
    (control, module)
}

impl Bluetooth {
    fn menu_open(&self) -> bool {
        self.popup.upgrade().is_some_and(|popup| popup.is_visible())
    }

    fn known_connected(&self, path: &str) -> bool {
        matches!(self.status.borrow().as_ref(), Some(Status::Ready(_, devices))
            if devices.iter().any(|device| device.connected && device.path.as_str() == path))
    }

    fn queue_refresh(self: &Rc<Self>) {
        if self.event_pending.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(120), move || {
            if let Some(module) = weak.upgrade() {
                module.event_pending.set(false);
                module.refresh();
            }
        });
    }

    fn adapter(&self) -> Option<Adapter> {
        match self.status.borrow().as_ref() {
            Some(Status::Ready(adapter, _)) => Some(adapter.clone()),
            _ => None,
        }
    }

    fn refresh(self: &Rc<Self>) {
        self.refresh_pending.set(true);
        if self.refresh_running.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            while let Some(module) = weak.upgrade() {
                if !module.refresh_pending.replace(false) {
                    module.refresh_running.set(false);
                    break;
                }
                let bus = module.bus.borrow().clone();
                drop(module);
                let bus = match bus {
                    Some(bus) => Some(bus),
                    None => gio::bus_get_future(gio::BusType::System).await.ok(),
                };
                let Some(module) = weak.upgrade() else { break };
                if module.bus.borrow().is_none()
                    && let Some(bus) = &bus
                {
                    module.subscribe(bus);
                    module.bus.replace(Some(bus.clone()));
                }
                drop(module);
                let status = match bus {
                    Some(bus) => bluez::status(&bus).await,
                    None => Status::Unavailable,
                };
                if let Some(module) = weak.upgrade()
                    && module.status.borrow().as_ref() != Some(&status)
                {
                    module.status.replace(Some(status));
                    if !module.adapter().is_some_and(|adapter| {
                        adapter.powered
                            && module
                                .discovery
                                .borrow()
                                .as_ref()
                                .is_some_and(|scan| scan.path == adapter.path)
                    }) {
                        module.stop_scan();
                    }
                    module.update_controls();
                    module.update_list();
                }
            }
        });
    }

    fn subscribe(self: &Rc<Self>, bus: &gio::DBusConnection) {
        let flags = gio::DBusSignalFlags::NONE;
        let mut subscriptions = self.subscriptions.borrow_mut();
        let weak = Rc::downgrade(self);
        subscriptions.push(bus.subscribe_to_signal(
            Some(bluez::DBUS),
            Some(bluez::DBUS),
            Some("NameOwnerChanged"),
            Some(bluez::DBUS_PATH),
            Some(bluez::SERVICE),
            flags,
            move |_| {
                if let Some(module) = weak.upgrade() {
                    module.stop_scan();
                    module.pairing.cancel();
                    module.refresh();
                }
            },
        ));
        let weak = Rc::downgrade(self);
        subscriptions.push(bus.subscribe_to_signal(
            Some(bluez::SERVICE),
            Some(bluez::OBJECTS),
            None,
            Some("/"),
            None,
            flags,
            move |signal| {
                if let Some(module) = weak.upgrade()
                    && bluez::objects_changed(signal, module.menu_open(), |path| {
                        module.known_connected(path)
                    })
                {
                    module.queue_refresh();
                }
            },
        ));
        let weak = Rc::downgrade(self);
        subscriptions.push(bus.subscribe_to_signal(
            Some(bluez::SERVICE),
            Some(bluez::PROPERTIES),
            Some("PropertiesChanged"),
            None,
            None,
            flags,
            move |signal| {
                if let Some(module) = weak.upgrade()
                    && bluez::properties_changed(
                        signal.parameters,
                        module.menu_open(),
                        module.known_connected(signal.object_path),
                    )
                {
                    module.queue_refresh();
                }
            },
        ));
    }

    fn update_controls(&self) {
        let status = self.status.borrow();
        let scanning = self.discovery.borrow().is_some();
        let busy = self.busy.get();
        let (icon, summary, powered) = match status.as_ref() {
            None => (
                "bluetooth-disabled-symbolic",
                tr("checking-bluetooth").into(),
                false,
            ),
            Some(Status::Unavailable) => (
                "bluetooth-disabled-symbolic",
                tr("bluez-service-unavailable").into(),
                false,
            ),
            Some(Status::MissingAdapter) => (
                "bluetooth-hardware-disabled-symbolic",
                tr("bluetooth-adapter-not-found").into(),
                false,
            ),
            Some(Status::Ready(adapter, _)) if !adapter.powered => (
                "bluetooth-disabled-symbolic",
                tr("bluetooth-is-off").into(),
                false,
            ),
            Some(Status::Ready(_, _)) if scanning => (
                "bluetooth-acquiring-symbolic",
                tr("searching-for-devices").into(),
                true,
            ),
            Some(Status::Ready(_, devices)) => {
                let connected = devices
                    .iter()
                    .filter(|device| device.connected)
                    .collect::<Vec<_>>();
                match connected.as_slice() {
                    [] => (
                        "bluetooth-disconnected-symbolic",
                        tr("bluetooth-is-on").into(),
                        true,
                    ),
                    [device] => (
                        "bluetooth-active-symbolic",
                        tr_format("connected", &[("a1", format!("{}", device.name))]),
                        true,
                    ),
                    _ => (
                        "bluetooth-active-symbolic",
                        crate::panel::i18n::count("connected-devices-count", connected.len()),
                        true,
                    ),
                }
            }
        };
        self.icon.set_icon_name(Some(icon));
        if self.control.tooltip_text().as_deref() != Some(summary.as_str()) {
            let enabled = self.control.has_tooltip();
            self.control.set_tooltip_text(Some(&summary));
            self.control.set_has_tooltip(enabled);
        }
        self.status_label.set_text(&summary);
        self.radio
            .set_label(if powered { tr("disable") } else { tr("enable") });
        self.radio
            .set_visible(matches!(status.as_ref(), Some(Status::Ready(..))));
        self.radio.set_sensitive(!busy);
        self.scan.set_visible(powered);
        self.scan.set_sensitive(!busy);
        self.scan.set_label(if scanning {
            tr("stop-search")
        } else {
            tr("find-devices")
        });
        self.devices.set_visible(powered);
        self.list.set_sensitive(!busy);
    }

    fn update_list(self: &Rc<Self>) {
        while let Some(row) = self.list.first_child() {
            self.list.remove(&row);
        }
        let status = self.status.borrow();
        let Some(Status::Ready(adapter, devices)) = status.as_ref() else {
            return;
        };
        if !adapter.powered {
            return;
        }
        if devices.is_empty() {
            let empty = label();
            empty.add_css_class("dim-label");
            empty.set_text(tr("no-devices-found-yet"));
            self.list.append(&empty);
        }
        for device in devices {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let info = gtk::Box::new(gtk::Orientation::Vertical, 0);
            info.set_hexpand(true);
            info.set_valign(gtk::Align::Center);
            let name = gtk::Label::new(Some(&device.name));
            name.set_xalign(0.0);
            name.set_max_width_chars(20);
            name.set_ellipsize(gtk::pango::EllipsizeMode::End);
            let detail = gtk::Label::new(Some(if device.connected {
                tr("connected-2")
            } else if device.paired {
                tr("paired")
            } else {
                tr("new-device")
            }));
            detail.set_xalign(0.0);
            detail.add_css_class("dim-label");
            info.append(&name);
            info.append(&detail);
            let action = gtk::Button::with_label(if device.connected {
                tr("turn-off")
            } else if device.paired {
                tr("connect")
            } else {
                tr("pair")
            });
            action.set_valign(gtk::Align::Center);
            let device = device.clone();
            let weak = Rc::downgrade(self);
            action.connect_clicked(move |_| {
                if let Some(module) = weak.upgrade() {
                    module.run(if device.connected {
                        Action::Disconnect(device.clone())
                    } else if device.paired {
                        Action::Connect(device.clone())
                    } else {
                        Action::Pair(device.clone())
                    });
                }
            });
            row.append(&info);
            row.append(&action);
            self.list.append(&row);
        }
    }

    fn show_message(&self, text: Option<&str>) {
        self.message.set_text(text.unwrap_or_default());
        self.message.set_visible(text.is_some());
    }

    fn run(self: &Rc<Self>, action: Action) {
        let Some(bus) = self.bus.borrow().clone() else {
            return;
        };
        if self.busy.replace(true) {
            return;
        }
        if matches!(action, Action::Power(_) | Action::Pair(_)) {
            self.stop_scan();
        }
        let pairing = self.pairing.clone();
        if matches!(action, Action::Pair(_)) {
            pairing.prepare();
            self.show_message(Some(tr("pairing")));
        } else {
            self.show_message(None);
        }
        self.update_controls();
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let result = match action {
                Action::Power(adapter) => bluez::call(
                    &bus,
                    bluez::SERVICE,
                    &adapter.path,
                    bluez::PROPERTIES,
                    "Set",
                    Some(
                        &(bluez::ADAPTER, "Powered", (!adapter.powered).to_variant()).to_variant(),
                    ),
                    4000,
                )
                .await
                .map(|_| ()),
                Action::StartScan(path) => match bluez::owner(&bus).await {
                    Ok(owner) => {
                        let result = bluez::call(
                            &bus,
                            &owner,
                            &path,
                            bluez::ADAPTER,
                            "StartDiscovery",
                            None,
                            4000,
                        )
                        .await
                        .map(|_| ());
                        if result.is_ok() {
                            if let Some(module) = weak.upgrade()
                                && module
                                    .popup
                                    .upgrade()
                                    .is_some_and(|popup| popup.is_visible())
                            {
                                module.begin_scan(owner, path);
                            } else {
                                bluez::stop_scan(&bus, &owner, &path).await;
                            }
                        }
                        result
                    }
                    Err(error) => Err(error),
                },
                Action::Connect(device) | Action::Disconnect(device) => {
                    let method = if device.connected {
                        "Disconnect"
                    } else {
                        "Connect"
                    };
                    bluez::call(
                        &bus,
                        bluez::SERVICE,
                        &device.path,
                        bluez::DEVICE,
                        method,
                        None,
                        20000,
                    )
                    .await
                    .map(|_| ())
                }
                Action::Pair(device) => pairing.pair(&bus, device).await,
            };
            if let Some(module) = weak.upgrade() {
                module.busy.set(false);
                module.show_message(result.as_ref().err().map(bluez::error_message));
                module.update_controls();
                module.refresh();
            }
        });
    }

    fn begin_scan(self: &Rc<Self>, owner: String, path: ObjectPath) {
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(Duration::from_secs(15), move || {
            if let Some(module) = weak.upgrade() {
                module.stop_scan();
            }
        });
        self.discovery
            .replace(Some(Discovery { owner, path, timer }));
    }

    fn stop_scan(&self) {
        let Some(scan) = self.discovery.take() else {
            return;
        };
        if let Some(source) = glib::MainContext::default().find_source_by_id(&scan.timer) {
            source.destroy();
        }
        if let Some(bus) = self.bus.borrow().clone() {
            glib::MainContext::default().spawn_local(async move {
                bluez::stop_scan(&bus, &scan.owner, &scan.path).await;
            });
        }
        self.update_controls();
    }
}

impl Drop for Bluetooth {
    fn drop(&mut self) {
        self.pairing.cancel();
        self.stop_scan();
    }
}
