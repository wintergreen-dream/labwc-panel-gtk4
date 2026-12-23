use crate::panel::i18n::{message as tr_format, text as tr};
mod network;

use super::{button, popup_heading};
use crate::panel::{keyboard_popover_toggle, popover};
use glib::variant::ObjectPath;
use gtk::{gio, glib, prelude::*};
use network::{AccessPoint, Change, Status};
use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::Rc,
    time::Duration,
};

pub struct Wifi {
    bus: OnceCell<gio::DBusConnection>,
    subscriptions: RefCell<Vec<gio::SignalSubscription>>,
    control: gtk::Button,
    icon: gtk::Image,
    popup: glib::WeakRef<gtk::Popover>,
    heading: gtk::Label,
    message: gtk::Label,
    details: gtk::Expander,
    details_text: gtk::Label,
    radio: gtk::Button,
    scan: gtk::Button,
    disconnect: gtk::Button,
    list: gtk::ListBox,
    access_points: gtk::ScrolledWindow,
    password_box: gtk::Box,
    password_title: gtk::Label,
    password: gtk::PasswordEntry,
    target: RefCell<Option<(AccessPoint, ObjectPath)>>,
    status: RefCell<Option<Status>>,
    refreshing: Cell<bool>,
    pending_refresh: Cell<bool>,
    scheduled_refresh: RefCell<Option<glib::SourceId>>,
    busy: Cell<bool>,
}

pub fn start(win: &gtk::Window, height: i32) -> (gtk::Button, Rc<Wifi>) {
    let (control, icon) = button(height, "wifi", "network-wireless-offline-symbolic", "Wi-Fi");
    let popup = popover(&control);
    popup.set_widget_name("labwc-wifi");
    crate::panel::suppress_tooltip(&control, &popup);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
    content.set_size_request(300, -1);
    let heading = popup_heading("Wi-Fi");
    heading.set_ellipsize(gtk::pango::EllipsizeMode::End);
    content.append(&heading);

    let controls = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let radio = gtk::Button::with_label(tr("enable"));
    let scan = gtk::Button::with_label(tr("refresh"));
    let disconnect = gtk::Button::with_label(tr("disconnect"));
    for button in [&radio, &scan, &disconnect] {
        button.set_hexpand(true);
        controls.append(button);
    }
    content.append(&controls);
    let details = gtk::Expander::new(Some(tr("connection-details")));
    let details_text = gtk::Label::new(None);
    details_text.set_xalign(0.0);
    details_text.set_wrap(true);
    details_text.set_max_width_chars(33);
    details_text.set_selectable(true);
    details.set_child(Some(&details_text));
    details.set_visible(false);
    content.append(&details);

    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::None);
    let access_points = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .min_content_height(48)
        .max_content_height(245)
        .propagate_natural_height(true)
        .child(&list)
        .build();
    content.append(&access_points);

    let password_box = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let password_title = gtk::Label::new(None);
    password_title.set_xalign(0.0);
    password_title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    let password = gtk::PasswordEntry::new();
    password.set_placeholder_text(Some(tr("wi-fi-password")));
    password.set_show_peek_icon(true);
    let submit = gtk::Button::with_label(tr("connect-to-network"));
    let cancel = gtk::Button::with_label(tr("cancel"));
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    actions.set_halign(gtk::Align::End);
    actions.append(&cancel);
    actions.append(&submit);
    password_box.append(&password_title);
    password_box.append(&password);
    password_box.append(&actions);
    password_box.set_visible(false);
    content.append(&password_box);
    let message = gtk::Label::new(None);
    message.set_wrap(true);
    message.set_max_width_chars(42);
    message.set_xalign(0.0);
    message.set_visible(false);
    content.append(&message);
    popup.set_child(Some(&content));

    let wifi = Rc::new(Wifi {
        bus: OnceCell::new(),
        subscriptions: RefCell::new(Vec::new()),
        control: control.clone(),
        icon,
        popup: popup.downgrade(),
        heading,
        message,
        details,
        details_text,
        radio,
        scan,
        disconnect,
        list,
        access_points,
        password_box,
        password_title,
        password,
        target: RefCell::new(None),
        status: RefCell::new(None),
        refreshing: Cell::new(false),
        pending_refresh: Cell::new(false),
        scheduled_refresh: RefCell::new(None),
        busy: Cell::new(false),
    });
    let toggle = keyboard_popover_toggle(win, &popup);
    control.connect_clicked(move |_| toggle());

    let weak = Rc::downgrade(&wifi);
    popup.connect_show(move |_| {
        if let Some(wifi) = weak.upgrade() {
            wifi.refresh();
        }
    });
    let weak = Rc::downgrade(&wifi);
    popup.connect_hide(move |_| {
        if let Some(wifi) = weak.upgrade() {
            wifi.cancel_password();
        }
    });
    let weak = Rc::downgrade(&wifi);
    wifi.radio.connect_clicked(move |_| {
        if let Some(wifi) = weak.upgrade() {
            wifi.toggle_radio();
        }
    });
    let weak = Rc::downgrade(&wifi);
    wifi.scan.connect_clicked(move |_| {
        if let Some(wifi) = weak.upgrade() {
            wifi.rescan();
        }
    });
    let weak = Rc::downgrade(&wifi);
    wifi.disconnect.connect_clicked(move |_| {
        if let Some(wifi) = weak.upgrade() {
            wifi.disconnect();
        }
    });
    let weak = Rc::downgrade(&wifi);
    cancel.connect_clicked(move |_| {
        if let Some(wifi) = weak.upgrade() {
            wifi.cancel_password();
        }
    });
    let weak = Rc::downgrade(&wifi);
    let submit_password = move || {
        if let Some(wifi) = weak.upgrade() {
            wifi.submit_password();
        }
    };
    let submit_click = submit_password.clone();
    submit.connect_clicked(move |_| submit_click());
    wifi.password.connect_activate(move |_| submit_password());
    wifi.update();
    wifi.refresh();
    (control, wifi)
}

impl Wifi {
    fn watch(self: &Rc<Self>, bus: &gio::DBusConnection) {
        use network::{NM, PROPERTIES, ROOT, WIRELESS};
        let flags = gio::DBusSignalFlags::NONE;
        let weak = Rc::downgrade(self);
        let properties = bus.subscribe_to_signal(
            Some(NM),
            Some(PROPERTIES),
            Some("PropertiesChanged"),
            None,
            None,
            flags,
            move |signal| {
                if let Some(wifi) = weak.upgrade() {
                    wifi.properties_changed(signal);
                }
            },
        );
        let weak = Rc::downgrade(self);
        let devices = bus.subscribe_to_signal(
            Some(NM),
            Some(NM),
            None,
            Some(ROOT),
            None,
            flags,
            move |signal| {
                if matches!(signal.signal_name, "DeviceAdded" | "DeviceRemoved")
                    && let Some(wifi) = weak.upgrade()
                {
                    wifi.queue_refresh();
                }
            },
        );
        let weak = Rc::downgrade(self);
        let access_points = bus.subscribe_to_signal(
            Some(NM),
            Some(WIRELESS),
            None,
            None,
            None,
            flags,
            move |signal| {
                if matches!(
                    signal.signal_name,
                    "AccessPointAdded" | "AccessPointRemoved"
                ) && let Some(wifi) = weak.upgrade()
                    && wifi.menu_open()
                {
                    wifi.queue_refresh();
                }
            },
        );
        let weak = Rc::downgrade(self);
        let service = bus.subscribe_to_signal(
            Some("org.freedesktop.DBus"),
            Some("org.freedesktop.DBus"),
            Some("NameOwnerChanged"),
            Some("/org/freedesktop/DBus"),
            Some(NM),
            flags,
            move |_| {
                if let Some(wifi) = weak.upgrade() {
                    wifi.queue_refresh();
                }
            },
        );
        let weak = Rc::downgrade(self);
        let resume = bus.subscribe_to_signal(
            Some("org.freedesktop.login1"),
            Some("org.freedesktop.login1.Manager"),
            Some("PrepareForSleep"),
            Some("/org/freedesktop/login1"),
            None,
            flags,
            move |signal| {
                if signal.parameters.get::<(bool,)>() == Some((false,))
                    && let Some(wifi) = weak.upgrade()
                {
                    wifi.queue_refresh();
                }
            },
        );
        self.subscriptions
            .replace(vec![properties, devices, access_points, service, resume]);
    }

    fn menu_open(&self) -> bool {
        self.popup.upgrade().is_some_and(|popup| popup.is_visible())
    }

    fn properties_changed(self: &Rc<Self>, signal: gio::DBusSignalRef<'_>) {
        let mut state = self.status.borrow_mut();
        let current = state.as_mut().and_then(|state| state.current.as_mut());
        match network::property_change(
            signal,
            current.as_ref().map(|ap| &ap.path),
            self.menu_open(),
        ) {
            Some(Change::Strength(strength)) if !self.refreshing.get() => {
                if let Some(ap) = current.filter(|ap| ap.strength != strength) {
                    ap.strength = strength;
                    self.update_indicator(state.as_ref());
                }
            }
            Some(_) => self.queue_refresh(),
            None => (),
        }
    }

    fn queue_refresh(self: &Rc<Self>) {
        // NetworkManager often sends several related changes for one transition.
        self.schedule_refresh(Duration::from_millis(120));
    }

    fn schedule_refresh(self: &Rc<Self>, delay: Duration) {
        if self.scheduled_refresh.borrow().is_some() {
            return;
        }
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(delay, move || {
            if let Some(wifi) = weak.upgrade() {
                wifi.scheduled_refresh.take();
                wifi.refresh();
            }
        });
        self.scheduled_refresh.replace(Some(timer));
    }

    fn refresh(self: &Rc<Self>) {
        if let Some(timer) = self.scheduled_refresh.take() {
            timer.remove();
        }
        self.pending_refresh.set(true);
        if self.refreshing.replace(true) {
            return;
        }
        let wifi = self.clone();
        glib::spawn_future_local(async move {
            while wifi.pending_refresh.replace(false) {
                if wifi.bus.get().is_none()
                    && let Ok(bus) = gio::bus_get_future(gio::BusType::System).await
                {
                    wifi.watch(&bus);
                    let _ = wifi.bus.set(bus);
                }
                let status = if let Some(bus) = wifi.bus.get() {
                    Status::load(bus, wifi.menu_open()).await.ok()
                } else {
                    wifi.schedule_refresh(Duration::from_secs(10));
                    None
                };
                if *wifi.status.borrow() != status {
                    wifi.status.replace(status);
                    wifi.update();
                }
            }
            wifi.refreshing.set(false);
        });
    }

    fn update_indicator(&self, state: Option<&Status>) {
        let (caption, icon) = match state {
            None => (
                tr("networkmanager-unavailable").into(),
                "network-wireless-offline-symbolic",
            ),
            Some(status) if status.device.is_none() => (
                tr("wi-fi-adapter-unavailable").into(),
                "network-wireless-offline-symbolic",
            ),
            Some(status) if !status.hardware_enabled => (
                tr("wi-fi-is-blocked").into(),
                "network-wireless-hardware-disabled-symbolic",
            ),
            Some(status) if !status.enabled => (
                tr("wi-fi-is-off").into(),
                "network-wireless-disabled-symbolic",
            ),
            Some(status) => {
                if let Some(ap) = &status.current {
                    (
                        format!("{} · {}%", ap.name(), ap.strength),
                        signal_icon(ap.strength),
                    )
                } else {
                    (
                        tr("wi-fi-not-connected").into(),
                        "network-wireless-offline-symbolic",
                    )
                }
            }
        };
        self.control.set_tooltip_text(Some(&caption));
        self.control.set_has_tooltip(!self.menu_open());
        self.heading.set_text(&caption);
        self.icon.set_icon_name(Some(icon));
    }

    fn update(self: &Rc<Self>) {
        let state = self.status.borrow();
        self.update_indicator(state.as_ref());
        let ready = state
            .as_ref()
            .is_some_and(|status| status.device.is_some() && status.hardware_enabled);
        let enabled = ready && state.as_ref().is_some_and(|status| status.enabled);
        self.radio
            .set_label(if enabled { tr("disable") } else { tr("enable") });
        self.radio.set_sensitive(ready && !self.busy.get());
        self.scan.set_sensitive(enabled && !self.busy.get());
        let connected = enabled
            && state
                .as_ref()
                .is_some_and(|status| status.current.is_some());
        self.disconnect.set_visible(connected);
        self.disconnect.set_sensitive(!self.busy.get());
        let details = state
            .as_ref()
            .filter(|status| connected && !status.details.is_empty());
        self.details.set_visible(details.is_some());
        if let Some(status) = details {
            let text = status.details.join("\n");
            if self.details_text.text() != text {
                self.details_text.set_text(&text);
            }
        } else {
            self.details.set_expanded(false);
        }
        self.access_points.set_visible(enabled);
        self.list
            .set_sensitive(!self.busy.get() && self.target.borrow().is_none());
        if !enabled {
            self.cancel_password();
        }

        while let Some(row) = self.list.first_child() {
            self.list.remove(&row);
        }
        if let Some(status) = state.as_ref().filter(|_| enabled) {
            if status.networks.is_empty() {
                self.list
                    .append(&gtk::Label::new(Some(tr("no-networks-available"))));
            }
            for ap in &status.networks {
                let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                let signal = gtk::Image::from_icon_name(signal_icon(ap.strength));
                signal.set_pixel_size(16);
                line.append(&signal);
                let label = gtk::Label::new(Some(&ap.name()));
                label.set_xalign(0.0);
                label.set_hexpand(true);
                label.set_ellipsize(gtk::pango::EllipsizeMode::End);
                line.append(&label);
                let current = status.current.as_ref() == Some(ap);
                let marker = gtk::Image::new();
                marker.set_pixel_size(16);
                marker.set_size_request(16, 16);
                if current {
                    marker.set_icon_name(Some("object-select-symbolic"));
                } else if ap.is_secured() {
                    marker.set_icon_name(Some("network-wireless-encrypted-symbolic"));
                }
                line.append(&marker);

                let button = gtk::Button::builder().child(&line).build();
                button.add_css_class("flat");
                if current {
                    button.set_focusable(false);
                    button.set_can_target(false);
                } else {
                    let weak = Rc::downgrade(self);
                    let ap = ap.clone();
                    button.connect_clicked(move |_| {
                        if let Some(wifi) = weak.upgrade() {
                            wifi.select_network(ap.clone());
                        }
                    });
                }
                self.list.append(
                    &gtk::ListBoxRow::builder()
                        .activatable(false)
                        .tooltip_text(if current { tr("connected-2") } else { "" })
                        .child(&button)
                        .build(),
                );
            }
        }
    }

    fn status_message(&self, message: Option<&str>) {
        self.message.set_text(message.unwrap_or_default());
        self.message.set_visible(message.is_some());
    }

    fn cancel_password(&self) {
        self.target.take();
        self.password.set_text("");
        self.password_box.set_visible(false);
        self.list.set_sensitive(!self.busy.get());
    }

    fn connection(&self) -> Option<(gio::DBusConnection, ObjectPath)> {
        let device = self.status.borrow().as_ref()?.device.clone()?;
        Some((self.bus.get()?.clone(), device))
    }

    fn operation<F>(self: &Rc<Self>, message: &str, job: F)
    where
        F: Future<Output = Result<(), String>> + 'static,
    {
        if self.busy.replace(true) {
            return;
        }
        self.status_message(Some(message));
        self.update();
        let wifi = self.clone();
        glib::spawn_future_local(async move {
            let result = job.await;
            wifi.busy.set(false);
            wifi.status_message(result.as_ref().err().map(String::as_str));
            wifi.update();
            wifi.refresh();
        });
    }

    fn toggle_radio(self: &Rc<Self>) {
        let Some((bus, device)) = self.connection() else {
            return;
        };
        let enabled = self
            .status
            .borrow()
            .as_ref()
            .is_some_and(|state| state.enabled);
        self.cancel_password();
        self.operation(tr("switching-wi-fi"), async move {
            network::set_radio(&bus, !enabled).await?;
            if !enabled {
                let _ = network::request_scan(&bus, &device).await;
            }
            Ok(())
        });
    }

    fn disconnect(self: &Rc<Self>) {
        let Some((bus, device)) = self.connection() else {
            return;
        };
        self.operation(tr("disconnecting"), async move {
            network::disconnect(&bus, &device).await
        });
    }

    fn rescan(self: &Rc<Self>) {
        let Some((bus, device)) = self.connection() else {
            return;
        };
        self.operation(tr("searching-for-networks"), async move {
            network::request_scan(&bus, &device).await?;
            glib::timeout_future(Duration::from_secs(2)).await;
            Ok(())
        });
    }

    fn select_network(self: &Rc<Self>, ap: AccessPoint) {
        let Some((bus, device)) = self.connection() else {
            return;
        };
        let weak = Rc::downgrade(self);
        self.operation(tr("checking-profile"), async move {
            let profile = ap.saved_profile(&bus, &device).await;
            if profile.is_none() && ap.needs_password() {
                if let Some(wifi) = weak.upgrade()
                    && wifi.popup.upgrade().is_some_and(|popup| popup.is_visible())
                {
                    wifi.password_title.set_text(&tr_format(
                        "password-for",
                        &[("a1", format!("{}", ap.name()))],
                    ));
                    wifi.target.replace(Some((ap, device)));
                    wifi.password_box.set_visible(true);
                    wifi.password.grab_focus();
                }
                return Ok(());
            }
            ap.activate(&bus, &device, profile, None).await
        });
    }

    fn submit_password(self: &Rc<Self>) {
        if self.busy.get() {
            return;
        }
        let password = self.password.text().to_string();
        if password.is_empty() {
            self.status_message(Some(tr("enter-the-network-password")));
            return;
        }
        let Some((ap, device)) = self.target.take() else {
            return;
        };
        let Some(bus) = self.bus.get().cloned() else {
            return;
        };
        self.cancel_password();
        self.operation(tr("connecting"), async move {
            ap.activate(&bus, &device, None, Some(&password)).await
        });
    }
}

impl Drop for Wifi {
    fn drop(&mut self) {
        if let Some(timer) = self.scheduled_refresh.take() {
            timer.remove();
        }
    }
}

fn signal_icon(strength: u8) -> &'static str {
    match strength {
        0 => "network-wireless-signal-none-symbolic",
        1..=24 => "network-wireless-signal-weak-symbolic",
        25..=49 => "network-wireless-signal-ok-symbolic",
        50..=74 => "network-wireless-signal-good-symbolic",
        _ => "network-wireless-signal-excellent-symbolic",
    }
}
