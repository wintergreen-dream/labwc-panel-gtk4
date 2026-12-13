use super::{button, popup_body, popup_heading, power_profiles::Profiles};
use crate::panel::i18n::{message as tr_format, text as tr};
use crate::panel::{keyboard_popover_toggle, popover, suppress_tooltip};
use glib::variant::ToVariant;
use gtk::{gio, glib, prelude::*};
use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::HashMap,
    rc::Rc,
};

const SERVICE: &str = "org.freedesktop.UPower";
const PATH: &str = "/org/freedesktop/UPower/devices/DisplayDevice";
const DEVICE: &str = "org.freedesktop.UPower.Device";
const NOTIFY: &str = "org.freedesktop.Notifications";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const DBUS: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";

type Properties = HashMap<String, glib::Variant>;
const DISPLAY_FIELDS: &[&str] = &[
    "IsPresent",
    "Percentage",
    "State",
    "TimeToFull",
    "TimeToEmpty",
    "EnergyRate",
    "Energy",
    "EnergyFull",
];

#[derive(Clone, Copy, PartialEq)]
struct Power {
    percent: u8,
    state: u32,
    seconds: Option<i64>,
    rate: Option<f64>,
    energy: Option<(f64, f64)>,
}

pub struct Battery {
    control: gtk::Button,
    icon: gtk::Image,
    session: OnceCell<gio::DBusConnection>,
    system: OnceCell<gio::DBusConnection>,
    state: Cell<Option<Power>>,
    properties: RefCell<Option<Properties>>,
    popup: glib::WeakRef<gtk::Popover>,
    summary: gtk::Label,
    details: gtk::Label,
    level: gtk::ProgressBar,
    threshold: u8,
    warned: Cell<bool>,
    revision: Cell<u64>,
    system_watches: OnceCell<[gio::SignalSubscription; 2]>,
    notify_watch: OnceCell<gio::SignalSubscription>,
}

pub fn start(win: &gtk::Window, height: i32, threshold: u8) -> (gtk::Button, Rc<Battery>) {
    let (control, icon) = button(
        height,
        "battery",
        "system-shutdown-symbolic",
        tr("battery-unavailable"),
    );
    let popup = popover(&control);
    popup.set_widget_name("labwc-power");
    suppress_tooltip(&control, &popup);
    let body = popup_body(&popup);
    body.set_size_request(215, -1);
    let summary = popup_heading(tr("battery-unavailable"));
    body.append(&summary);
    let level = gtk::ProgressBar::new();
    level.set_visible(false);
    body.append(&level);
    let details = gtk::Label::new(None);
    details.set_xalign(0.0);
    details.set_max_width_chars(34);
    details.set_wrap(true);
    details.set_visible(false);
    body.append(&details);
    let profiles = Profiles::new(&body);
    popup.connect_show(move |_| profiles.update());
    let toggle = keyboard_popover_toggle(win, &popup);
    control.connect_clicked(move |_| toggle());
    let battery = Rc::new(Battery {
        control: control.clone(),
        icon,
        session: OnceCell::new(),
        system: OnceCell::new(),
        state: Cell::new(None),
        properties: RefCell::new(None),
        popup: popup.downgrade(),
        summary,
        details,
        level,
        threshold,
        warned: Cell::new(false),
        revision: Cell::new(0),
        system_watches: OnceCell::new(),
        notify_watch: OnceCell::new(),
    });
    let weak = Rc::downgrade(&battery);
    glib::spawn_future_local(async move {
        if let Ok(system) = gio::bus_get_future(gio::BusType::System).await
            && let Some(battery) = weak.upgrade()
        {
            battery.connect_upower(system);
        }
    });
    let weak = Rc::downgrade(&battery);
    glib::spawn_future_local(async move {
        if let Ok(bus) = gio::bus_get_future(gio::BusType::Session).await
            && let Some(battery) = weak.upgrade()
        {
            battery.connect_notifications(bus);
        }
    });
    (control, battery)
}

fn power_state(props: &Properties) -> Option<Power> {
    let present: bool = props.get("IsPresent")?.get()?;
    let percent: f64 = props.get("Percentage")?.get()?;
    let state = props.get("State").and_then(glib::Variant::get).unwrap_or(0);
    let float = |name| {
        props
            .get(name)?
            .get::<f64>()
            .filter(|n| n.is_finite() && *n >= 0.0)
    };
    let seconds = match state {
        1 => Some("TimeToFull"),
        2 => Some("TimeToEmpty"),
        _ => None,
    };
    let seconds = seconds
        .and_then(|key| props.get(key)?.get::<i64>())
        .filter(|value| *value > 0);
    (present && (0.0..=100.0).contains(&percent)).then_some(Power {
        percent: percent.round() as u8,
        state,
        seconds,
        rate: float("EnergyRate").filter(|n| *n > 0.0),
        energy: float("Energy").zip(float("EnergyFull").filter(|n| *n > 0.0)),
    })
}

impl Battery {
    fn connect_upower(self: &Rc<Self>, system: gio::DBusConnection) {
        let weak = Rc::downgrade(self);
        let changed = system.subscribe_to_signal(
            Some(SERVICE),
            Some(PROPERTIES),
            Some("PropertiesChanged"),
            Some(PATH),
            Some(DEVICE),
            gio::DBusSignalFlags::NONE,
            move |signal| {
                if let Some(battery) = weak.upgrade() {
                    battery.properties_changed(signal.parameters);
                }
            },
        );
        let weak = Rc::downgrade(self);
        let owner = system.subscribe_to_signal(
            Some(DBUS),
            Some(DBUS),
            Some("NameOwnerChanged"),
            Some(DBUS_PATH),
            Some(SERVICE),
            gio::DBusSignalFlags::NONE,
            move |_| {
                if let Some(battery) = weak.upgrade() {
                    battery.refresh();
                }
            },
        );
        let _ = self.system.set(system);
        let _ = self.system_watches.set([changed, owner]);
        self.refresh();
    }

    fn connect_notifications(self: &Rc<Self>, bus: gio::DBusConnection) {
        let weak = Rc::downgrade(self);
        let watch = bus.subscribe_to_signal(
            Some(DBUS),
            Some(DBUS),
            Some("NameOwnerChanged"),
            Some(DBUS_PATH),
            Some(NOTIFY),
            gio::DBusSignalFlags::NONE,
            move |_| {
                if let Some(battery) = weak.upgrade() {
                    battery.warn();
                }
            },
        );
        let _ = self.session.set(bus);
        let _ = self.notify_watch.set(watch);
        self.warn();
    }

    fn properties_changed(self: &Rc<Self>, parameters: &glib::Variant) {
        let Some((_, changed, invalidated)) = parameters.get::<(String, Properties, Vec<String>)>()
        else {
            return;
        };
        if invalidated
            .iter()
            .any(|field| DISPLAY_FIELDS.contains(&field.as_str()))
        {
            self.refresh();
            return;
        }
        let changed = changed
            .into_iter()
            .filter(|(field, _)| DISPLAY_FIELDS.contains(&field.as_str()))
            .collect::<Vec<_>>();
        if changed.is_empty() {
            return;
        }
        let mut cached = self.properties.borrow_mut();
        if let Some(properties) = cached.as_mut() {
            properties.extend(changed);
            let state = power_state(properties);
            drop(cached);
            self.update(state);
        } else {
            drop(cached);
            self.refresh();
        }
    }

    fn refresh(self: &Rc<Self>) {
        self.properties.take();
        let Some(system) = self.system.get().cloned() else {
            self.update(None);
            return;
        };
        let revision = self.revision.get().wrapping_add(1);
        self.revision.set(revision);
        let battery = self.clone();
        glib::spawn_future_local(async move {
            let data = system
                .call_future(
                    Some(SERVICE),
                    PATH,
                    PROPERTIES,
                    "GetAll",
                    Some(&(DEVICE,).to_variant()),
                    None,
                    gio::DBusCallFlags::NONE,
                    3000,
                )
                .await;
            if battery.revision.get() != revision {
                return;
            }
            let properties = data
                .ok()
                .and_then(|reply| reply.get::<(Properties,)>().map(|(props,)| props));
            let state = properties.as_ref().and_then(power_state);
            battery.properties.replace(properties);
            battery.update(state);
        });
    }

    fn description(&self) -> String {
        let Some(Power { percent, state, .. }) = self.state.get() else {
            return tr("battery-unavailable").into();
        };
        let name = match state {
            1 => tr("charging"),
            2 => tr("on-battery"),
            3 => tr("empty"),
            4 => tr("fully-charged"),
            5 => tr("waiting-to-charge"),
            6 => tr("waiting-to-discharge"),
            _ => return format!("{percent}%"),
        };
        format!("{percent}% · {name}")
    }

    fn is_low(&self) -> bool {
        self.state
            .get()
            .is_some_and(|Power { percent, state, .. }| {
                self.threshold > 0 && percent <= self.threshold && matches!(state, 2 | 3)
            })
    }

    fn update(self: &Rc<Self>, state: Option<Power>) {
        if self.state.replace(state) == state {
            self.warn();
            return;
        }
        let alert = self.is_low();
        if state.is_none_or(
            |Power {
                 percent: level,
                 state: power,
                 ..
             }| {
                matches!(power, 1 | 4 | 5) || level >= self.threshold.saturating_add(3).min(100)
            },
        ) {
            self.warned.set(false);
        }
        if let Some(Power {
            percent,
            state: power,
            ..
        }) = state
        {
            let icon = if power == 4 {
                "battery-level-100-charged-symbolic".into()
            } else if matches!(power, 1 | 5) {
                let level = (u16::from(percent) / 10 * 10).min(90);
                format!("battery-level-{level}-charging-symbolic")
            } else {
                let level = (u16::from(percent) + 5) / 10 * 10;
                format!("battery-level-{level}-symbolic")
            };
            self.icon.set_icon_name(Some(&icon));
        } else {
            self.icon.set_icon_name(Some("system-shutdown-symbolic"));
        }
        if alert {
            self.icon.add_css_class("error");
        } else {
            self.icon.remove_css_class("error");
        }
        let description = self.description();
        self.summary.set_text(&description);
        self.level.set_visible(state.is_some());
        let mut details = Vec::new();
        if let Some(power) = state {
            self.level.set_fraction(f64::from(power.percent) / 100.0);
            if let Some(seconds) = power.seconds {
                let title = if power.state == 1 {
                    tr("until-fully-charged")
                } else {
                    tr("remaining")
                };
                details.push(tr_format(
                    "h-min",
                    &[
                        ("title", format!("{}", title)),
                        ("a1", format!("{}", seconds / 3600)),
                        ("a2", format!("{:02}", seconds / 60 % 60)),
                    ],
                ));
            }
            if let Some(rate) = power.rate {
                details.push(tr_format("power-w", &[("rate", format!("{:.1}", rate))]));
            }
            if let Some((remaining, full)) = power.energy {
                details.push(tr_format(
                    "energy-wh",
                    &[
                        ("remaining", format!("{:.1}", remaining)),
                        ("full", format!("{:.1}", full)),
                    ],
                ));
            }
        }
        self.details.set_visible(!details.is_empty());
        self.details.set_text(&details.join("\n"));
        self.control.set_tooltip_text(Some(&description));
        self.control
            .set_has_tooltip(!self.popup.upgrade().is_some_and(|popup| popup.is_visible()));
        self.warn();
    }

    fn notification(
        &self,
        title: &str,
        description: &str,
        urgency: u8,
    ) -> Option<impl Future<Output = Result<glib::Variant, glib::Error>> + use<>> {
        let bus = self.session.get()?;
        let hints = HashMap::from([("urgency".to_owned(), urgency.to_variant())]);
        let args = (
            "labwc-panel-gtk4",
            0u32,
            "battery",
            title,
            description,
            Vec::<String>::new(),
            hints,
            -1i32,
        );
        Some(bus.call_future(
            Some(NOTIFY),
            "/org/freedesktop/Notifications",
            NOTIFY,
            "Notify",
            Some(&args.to_variant()),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            2500,
        ))
    }

    fn warn(self: &Rc<Self>) {
        if self.is_low()
            && !self.warned.get()
            && let Some(Power { percent: level, .. }) = self.state.get()
            && let Some(request) = self.notification(
                tr("low-battery"),
                &tr_format(
                    "remaining-connect-the-charger",
                    &[("level", format!("{}", level))],
                ),
                2,
            )
        {
            self.warned.set(true);
            let battery = self.clone();
            glib::spawn_future_local(async move {
                if request.await.is_err() {
                    battery.warned.set(false);
                }
            });
        }
    }
}
