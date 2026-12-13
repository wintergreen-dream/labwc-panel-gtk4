use super::popup_heading;
use crate::panel::i18n::text as tr;
use glib::variant::ToVariant;
use gtk::{gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

type Properties = HashMap<String, glib::Variant>;
const ENDPOINTS: [(&str, &str); 2] = [
    (
        "org.freedesktop.UPower.PowerProfiles",
        "/org/freedesktop/UPower/PowerProfiles",
    ),
    ("net.hadess.PowerProfiles", "/net/hadess/PowerProfiles"),
];

pub struct Profiles {
    select: gtk::DropDown,
    message: gtk::Label,
    update_ui: Cell<bool>,
    busy: Cell<bool>,
    service: Cell<Option<(&'static str, &'static str)>>,
    ids: RefCell<Vec<String>>,
}

impl Profiles {
    pub fn new(body: &gtk::Box) -> Rc<Self> {
        let title = popup_heading(tr("power-profile"));
        body.append(&title);
        let select = gtk::DropDown::from_strings(&[]);
        select.set_sensitive(false);
        body.append(&select);
        let message = gtk::Label::new(None);
        message.set_xalign(0.0);
        message.set_wrap(true);
        message.set_max_width_chars(36);
        body.append(&message);
        let profiles = Rc::new(Self {
            select,
            message,
            update_ui: Cell::new(false),
            busy: Cell::new(false),
            service: Cell::new(None),
            ids: RefCell::new(Vec::new()),
        });
        let weak = Rc::downgrade(&profiles);
        profiles.select.connect_selected_notify(move |select| {
            if let Some(profiles) = weak.upgrade()
                && !profiles.update_ui.get()
                && let Some(profile) = profiles
                    .ids
                    .borrow()
                    .get(select.selected() as usize)
                    .cloned()
            {
                profiles.set_profile(profile);
            }
        });
        profiles
    }

    pub fn update(self: &Rc<Self>) {
        if self.busy.replace(true) {
            return;
        }
        let profiles = self.clone();
        glib::spawn_future_local(async move {
            profiles.load().await;
            profiles.busy.set(false);
        });
    }

    fn set_profile(self: &Rc<Self>, profile: String) {
        let Some((service, path)) = self.service.get() else {
            return;
        };
        if self.busy.replace(true) {
            return;
        }
        self.select.set_sensitive(false);
        let profiles = self.clone();
        glib::spawn_future_local(async move {
            let success = if let Ok(bus) = gio::bus_get_future(gio::BusType::System).await {
                bus.call_future(
                    Some(service),
                    path,
                    "org.freedesktop.DBus.Properties",
                    "Set",
                    Some(&(service, "ActiveProfile", profile.to_variant()).to_variant()),
                    None,
                    gio::DBusCallFlags::NONE,
                    2200,
                )
                .await
                .is_ok()
            } else {
                false
            };
            profiles.load().await;
            if !success {
                profiles
                    .message
                    .set_text(tr("the-system-rejected-the-profile-change"));
            }
            profiles.busy.set(false);
        });
    }

    async fn load(&self) {
        self.service.set(None);
        if let Ok(bus) = gio::bus_get_future(gio::BusType::System).await {
            for (service, path) in &ENDPOINTS {
                let response = bus
                    .call_future(
                        Some(service),
                        path,
                        "org.freedesktop.DBus.Properties",
                        "GetAll",
                        Some(&(service,).to_variant()),
                        None,
                        gio::DBusCallFlags::NONE,
                        1600,
                    )
                    .await;
                if let Ok(response) = response
                    && let Some((props,)) = response.get::<(Properties,)>()
                    && let Some(items) = props
                        .get("Profiles")
                        .and_then(glib::Variant::get::<Vec<Properties>>)
                {
                    let active = props
                        .get("ActiveProfile")
                        .and_then(glib::Variant::get::<String>);
                    let ids = items
                        .into_iter()
                        .filter_map(|item| item.get("Profile")?.get::<String>())
                        .collect::<Vec<_>>();
                    let names = ids
                        .iter()
                        .map(|id| match id.as_str() {
                            "power-saver" => tr("power-saver"),
                            "balanced" => tr("balanced"),
                            "performance" => tr("performance"),
                            name => name,
                        })
                        .collect::<Vec<_>>();
                    self.update_ui.set(true);
                    self.select.set_model(Some(&gtk::StringList::new(&names)));
                    self.select.set_selected(
                        ids.iter()
                            .position(|id| Some(id) == active.as_ref())
                            .map_or(gtk::INVALID_LIST_POSITION, |i| i as u32),
                    );
                    self.select.set_sensitive(!ids.is_empty());
                    self.update_ui.set(false);
                    self.ids.replace(ids);
                    self.service.set(Some((service, path)));
                    let limited = props
                        .get("PerformanceDegraded")
                        .and_then(glib::Variant::get::<String>)
                        .is_some_and(|value| !value.is_empty());
                    self.message
                        .set_text(if limited && active.as_deref() == Some("performance") {
                            tr("performance-is-limited-by-the-system")
                        } else {
                            ""
                        });
                    return;
                }
            }
        }
        self.update_ui.set(true);
        self.select.set_model(Some(&gtk::StringList::new(&[])));
        self.select.set_sensitive(false);
        self.update_ui.set(false);
        self.ids.borrow_mut().clear();
        self.message
            .set_text(tr("power-profiles-service-unavailable"));
    }
}
