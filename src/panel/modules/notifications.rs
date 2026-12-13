mod mako;

use super::{button, popup_body, popup_heading};
use crate::panel::{i18n::text as tr, keyboard_popover_toggle, popover, suppress_tooltip};
use gtk::{gio, glib, prelude::*};
use std::{
    cell::{Cell, OnceCell},
    collections::HashMap,
    rc::Rc,
};

const BELL: &str = "preferences-system-notifications-symbolic";

struct Menu {
    popup: glib::WeakRef<gtk::Popover>,
    icon: gtk::Image,
    control: glib::WeakRef<gtk::Button>,
    mode_watches: OnceCell<[gio::SignalSubscription; 2]>,
    mode_read: Cell<u64>,
    list: gtk::Box,
    scroll: gtk::ScrolledWindow,
    status: gtk::Label,
    quiet: gtk::Switch,
    refresh: gtk::Button,
    dismiss: gtk::Button,
    busy: Cell<bool>,
    syncing: Cell<bool>,
}

enum Action {
    Refresh,
    Dismiss,
    Quiet(bool),
}

pub fn start(window: &gtk::Window, height: i32) -> gtk::Button {
    let title = tr("notifications-center");
    let (control, icon) = button(height, "notifications", BELL, title);
    control.update_property(&[gtk::accessible::Property::Label(title)]);
    let popup = popover(&control);
    suppress_tooltip(&control, &popup);
    let body = popup_body(&popup);
    body.append(&popup_heading(title));

    let quiet = gtk::Switch::new();
    let quiet_row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    let caption = gtk::Label::new(Some(tr("notifications-quiet")));
    caption.set_xalign(0.0);
    caption.set_hexpand(true);
    caption.set_mnemonic_widget(Some(&quiet));
    quiet_row.append(&caption);
    quiet_row.append(&quiet);
    body.append(&quiet_row);

    let list = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .min_content_width(285)
        .max_content_height(335)
        .propagate_natural_height(true)
        .child(&list)
        .build();
    scroll.set_visible(false);
    body.append(&scroll);
    let status = label("");
    status.set_visible(false);
    body.append(&status);

    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let refresh = gtk::Button::from_icon_name("view-refresh-symbolic");
    refresh.set_tooltip_text(Some(tr("refresh")));
    refresh.update_property(&[gtk::accessible::Property::Label(tr("refresh"))]);
    let dismiss = gtk::Button::with_label(tr("notifications-dismiss-all"));
    actions.append(&refresh);
    actions.append(&dismiss);
    body.append(&actions);

    let menu = Rc::new(Menu {
        popup: popup.downgrade(),
        icon,
        control: control.downgrade(),
        mode_watches: OnceCell::new(),
        mode_read: Cell::new(0),
        list,
        scroll,
        status,
        quiet,
        refresh,
        dismiss,
        busy: Cell::new(false),
        syncing: Cell::new(false),
    });
    menu.watch_mode();
    let state = menu.clone();
    popup.connect_show(move |_| state.run(Action::Refresh));
    let state = Rc::downgrade(&menu);
    popup.connect_hide(move |_| {
        if let Some(state) = state.upgrade() {
            state.clear_list();
        }
    });
    let state = Rc::downgrade(&menu);
    menu.refresh.connect_clicked(move |_| {
        if let Some(state) = state.upgrade() {
            state.run(Action::Refresh);
        }
    });
    let state = Rc::downgrade(&menu);
    menu.dismiss.connect_clicked(move |_| {
        if let Some(state) = state.upgrade() {
            state.run(Action::Dismiss);
        }
    });
    let state = Rc::downgrade(&menu);
    menu.quiet.connect_state_set(move |_, quiet| {
        if let Some(state) = state.upgrade()
            && !state.syncing.get()
        {
            state.run(Action::Quiet(quiet));
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    let toggle = keyboard_popover_toggle(window, &popup);
    control.connect_clicked(move |_| toggle());
    control
}

impl Menu {
    fn watch_mode(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Ok(bus) = gio::bus_get_future(gio::BusType::Session).await else {
                return;
            };
            let Some(menu) = weak.upgrade() else {
                return;
            };
            let refresh = {
                let bus = bus.clone();
                move || {
                    if let Some(menu) = weak.upgrade() {
                        menu.refresh_icon(bus.clone());
                    }
                }
            };
            let changed = refresh.clone();
            let modes = bus.subscribe_to_signal(
                Some(mako::SERVICE),
                Some("org.freedesktop.DBus.Properties"),
                Some("PropertiesChanged"),
                Some(mako::PATH),
                Some(mako::INTERFACE),
                gio::DBusSignalFlags::NONE,
                move |signal| {
                    type Properties = HashMap<String, glib::Variant>;
                    if let Some((_, properties, invalidated)) =
                        signal.parameters.get::<(String, Properties, Vec<String>)>()
                        && (properties.contains_key("Modes")
                            || invalidated.iter().any(|name| name == "Modes"))
                    {
                        changed();
                    }
                },
            );
            let owner_changed = refresh.clone();
            let owner = bus.subscribe_to_signal(
                Some("org.freedesktop.DBus"),
                Some("org.freedesktop.DBus"),
                Some("NameOwnerChanged"),
                Some("/org/freedesktop/DBus"),
                Some(mako::SERVICE),
                gio::DBusSignalFlags::NONE,
                move |_| owner_changed(),
            );
            let _ = menu.mode_watches.set([modes, owner]);
            refresh();
        });
    }

    fn refresh_icon(self: &Rc<Self>, bus: gio::DBusConnection) {
        let request = self.mode_read.get().wrapping_add(1);
        self.mode_read.set(request);
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let quiet = mako::quiet_status(&bus).await;
            if let Some(menu) = weak
                .upgrade()
                .filter(|menu| menu.mode_read.get() == request)
            {
                menu.update_icon(quiet);
                menu.sync_switch(quiet);
            }
        });
    }

    fn update_icon(&self, quiet: bool) {
        if quiet {
            let icon = gio::ThemedIcon::from_names(&[
                "notifications-disabled-symbolic",
                "notification-disabled-symbolic",
                "audio-volume-muted-symbolic",
            ]);
            self.icon.set_from_gicon(&icon);
        } else {
            self.icon.set_icon_name(Some(BELL));
        }
        if let Some(control) = self.control.upgrade() {
            let title = tr("notifications-center");
            let description = if quiet {
                format!("{title} · {}", tr("notifications-quiet"))
            } else {
                title.to_owned()
            };
            control.set_tooltip_text(Some(&description));
            control.set_has_tooltip(!self.popup.upgrade().is_some_and(|popup| popup.is_visible()));
            control.update_property(&[gtk::accessible::Property::Label(&description)]);
        }
    }

    fn sync_switch(&self, quiet: bool) {
        self.syncing.set(true);
        self.quiet.set_state(quiet);
        self.quiet.set_active(quiet);
        self.syncing.set(false);
    }

    fn run(self: &Rc<Self>, action: Action) {
        if self.busy.replace(true) {
            return;
        }
        self.refresh.set_sensitive(false);
        self.dismiss.set_sensitive(false);
        self.quiet.set_sensitive(false);
        self.message(tr("notifications-loading"), false);
        let menu = self.clone();
        glib::spawn_future_local(async move {
            let result = async {
                let client = mako::Client::connect().await?;
                let action_error = match action {
                    Action::Refresh => None,
                    Action::Dismiss => client.dismiss_all().await.err(),
                    Action::Quiet(quiet) => client.set_quiet(quiet).await.err(),
                };
                let mode_read = menu.mode_read.get();
                let view = client.view().await?;
                Ok::<_, String>((view, action_error, mode_read))
            }
            .await;
            menu.busy.set(false);
            menu.refresh.set_sensitive(true);
            if let Ok((view, _, mode_read)) = &result
                && menu.mode_read.get() == *mode_read
            {
                menu.update_icon(view.quiet);
                menu.sync_switch(view.quiet);
            }
            if !menu.popup.upgrade().is_some_and(|popup| popup.is_visible()) {
                return;
            }
            match result {
                Ok((view, error, _)) => {
                    menu.render(view);
                    if let Some(error) = error {
                        menu.message(&error, true);
                    }
                }
                Err(error) => {
                    menu.clear_list();
                    menu.message(&error, true);
                }
            }
        });
    }

    fn message(&self, text: &str, error: bool) {
        if error {
            self.status.add_css_class("error");
        } else {
            self.status.remove_css_class("error");
        }
        self.status.set_text(text);
        self.status.set_visible(!text.is_empty());
    }

    fn clear_list(&self) {
        while let Some(row) = self.list.first_child() {
            self.list.remove(&row);
        }
        self.scroll.set_visible(false);
    }

    fn render(&self, view: mako::View) {
        self.quiet.set_sensitive(true);
        self.dismiss.set_sensitive(!view.active.is_empty());
        self.clear_list();
        if view.active.is_empty() && view.history.is_empty() {
            self.message(tr("notifications-empty"), false);
            return;
        }

        self.message("", false);
        for (title, notifications) in [
            ("notifications-active", view.active),
            ("notifications-history", view.history),
        ] {
            if notifications.is_empty() {
                continue;
            }
            self.list.append(&popup_heading(tr(title)));
            for notification in notifications {
                self.list.append(&notification_row(notification));
            }
        }
        self.scroll.set_visible(true);
    }
}

fn notification_row(notification: mako::Notification) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Vertical, 3);
    let app = if notification.app.is_empty() {
        tr("notifications-unknown-app")
    } else {
        &notification.app
    };
    let app = label(app);
    app.add_css_class("dim-label");
    row.append(&app);
    if !notification.summary.is_empty() {
        row.append(&label(&notification.summary));
    }
    if !notification.body.is_empty() {
        row.append(&label(&notification.body));
    }
    row.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    row
}

fn label(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .max_width_chars(33)
        .build()
}
