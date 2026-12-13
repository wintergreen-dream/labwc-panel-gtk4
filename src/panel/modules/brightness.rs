use super::{WheelSlider, button, popup_body, popup_heading, scroll, volume_scale};
use crate::panel::i18n::{message as tr_format, text as tr};
use crate::panel::{gesture, keyboard_popover_toggle, popover};
use glib::variant::ToVariant;
use gtk::{gio, glib, prelude::*};
use std::{
    cell::Cell,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

pub struct Brightness {
    control: gtk::Button,
    popup: glib::WeakRef<gtk::Popover>,
    requested: Cell<Option<i32>>,
    running: Cell<bool>,
    internal: Cell<bool>,
    maximum: Cell<Option<u32>>,
    displayed: Cell<Option<Option<i32>>>,
    devices: Vec<PathBuf>,
    selected: gtk::DropDown,
    message: gtk::Label,
    presets: gtk::Box,
    scale: gtk::Scale,
    wheel: WheelSlider,
}

pub fn start(
    win: &gtk::Window,
    height: i32,
    config_device: Option<String>,
) -> (gtk::Button, Rc<Brightness>) {
    let (control, _) = button(
        height,
        "brightness",
        "display-brightness-symbolic",
        tr("screen-brightness"),
    );
    let popup = popover(&control);
    popup.set_widget_name("labwc-brightness");
    super::super::suppress_tooltip(&control, &popup);
    let body = popup_body(&popup);
    body.append(&popup_heading(tr("screen-brightness")));
    let devices = devices();
    let names = devices
        .iter()
        .map(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(tr("backlight"))
        })
        .collect::<Vec<_>>();
    let selected = gtk::DropDown::from_strings(&names);
    let index = config_device
        .as_deref()
        .and_then(|name| names.iter().position(|item| *item == name))
        .unwrap_or(0);
    selected.set_selected(if names.is_empty() {
        gtk::INVALID_LIST_POSITION
    } else {
        index as u32
    });
    selected.set_visible(names.len() > 1);
    body.append(&selected);
    let scale = volume_scale(5.0);
    body.append(&scale);
    let presets = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    body.append(&presets);
    let message = gtk::Label::new(None);
    message.set_wrap(true);
    message.set_max_width_chars(32);
    message.set_visible(false);
    body.append(&message);
    let wheel = WheelSlider::new(
        &control,
        "labwc-brightness-wheel",
        tr("screen-brightness"),
        5.0,
    );
    let brightness = Rc::new(Brightness {
        control: control.clone(),
        popup: popup.downgrade(),
        requested: Cell::new(None),
        running: Cell::new(false),
        internal: Cell::new(false),
        maximum: Cell::new(None),
        displayed: Cell::new(None),
        devices,
        selected,
        message,
        presets,
        scale: scale.clone(),
        wheel,
    });
    let weak = Rc::downgrade(&brightness);
    popup.connect_show(move |_| {
        if let Some(brightness) = weak.upgrade()
            && !brightness.running.get()
        {
            brightness.update();
        }
        scale.grab_focus();
    });
    let open = keyboard_popover_toggle(win, &popup);
    let weak = Rc::downgrade(&brightness);
    let toggle = move || {
        if let Some(brightness) = weak.upgrade() {
            brightness.wheel.popup.popdown();
            open();
        }
    };
    let click = toggle.clone();
    control.connect_clicked(move |_| click());
    for mouse_button in [2, 3] {
        let click = gesture(mouse_button);
        let toggle = toggle.clone();
        click.connect_released(move |_, _, _, _| toggle());
        control.add_controller(click);
    }
    let weak = Rc::downgrade(&brightness);
    scroll(&control, move |steps| {
        if let Some(brightness) = weak.upgrade() {
            let level = if brightness.running.get() {
                Some(brightness.scale.value() as i32)
            } else {
                brightness.level()
            };
            if let Some(level) = level {
                brightness.set(level + steps * 5);
                if !popup.is_visible() {
                    brightness.wheel.show();
                }
            }
        }
    });
    for scale in [&brightness.scale, &brightness.wheel.scale] {
        let weak = Rc::downgrade(&brightness);
        scale.connect_value_changed(move |scale| {
            if let Some(brightness) = weak.upgrade()
                && !brightness.internal.get()
            {
                brightness.set(scale.value().round() as i32);
                if brightness.wheel.popup.is_visible() {
                    brightness.wheel.schedule_hide();
                }
            }
        });
    }
    let weak = Rc::downgrade(&brightness);
    brightness.selected.connect_selected_notify(move |_| {
        if let Some(brightness) = weak.upgrade() {
            brightness.message.set_visible(false);
            brightness.maximum.set(None);
            brightness.update();
        }
    });
    for level in [25, 50, 75, 100] {
        let button = gtk::Button::with_label(&format!("{level}%"));
        button.add_css_class("suggested-action");
        let weak = Rc::downgrade(&brightness);
        button.connect_clicked(move |_| {
            if let Some(brightness) = weak.upgrade() {
                brightness.set(level);
            }
        });
        brightness.presets.append(&button);
    }
    brightness.update();
    let weak = Rc::downgrade(&brightness);
    glib::timeout_add_local(Duration::from_secs(1), move || {
        let Some(brightness) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if !brightness.running.get() {
            brightness.update();
        }
        glib::ControlFlow::Continue
    });
    (control, brightness)
}

fn devices() -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir("/sys/class/backlight") else {
        return Vec::new();
    };
    let mut devices = entries
        .flatten()
        .map(|entry| entry.path())
        .collect::<Vec<_>>();
    devices.sort_by_cached_key(|path| {
        (
            fs::read_to_string(path.join("type")).map_or(true, |kind| kind.trim() != "raw"),
            path.to_owned(),
        )
    });
    devices
}

fn value(path: &Path, file: &str) -> Option<u32> {
    fs::read_to_string(path.join(file))
        .ok()?
        .trim()
        .parse()
        .ok()
}

async fn write_level(device: &Path, max: u32, percent: i32) -> Result<(), String> {
    let level = ((u64::from(max) * percent as u64 + 50) / 100).clamp(1, u64::from(max)) as u32;
    let name = device
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(tr("backlight-unavailable"))?;
    let result = if let Ok(bus) = gio::bus_get_future(gio::BusType::System).await {
        bus.call_future(
            Some("org.freedesktop.login1"),
            "/org/freedesktop/login1/session/self",
            "org.freedesktop.login1.Session",
            "SetBrightness",
            Some(&("backlight", name, level).to_variant()),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            2000,
        )
        .await
        .map(|_| ())
    } else {
        Err(glib::Error::new(
            gio::IOErrorEnum::NotConnected,
            tr("logind-unavailable"),
        ))
    };
    if result.is_ok() {
        return Ok(());
    }
    fs::write(device.join("brightness"), level.to_string())
        .map_err(|_| tr("the-session-could-not-access-backlight-controls").to_string())
}

impl Brightness {
    fn device(&self) -> Option<&PathBuf> {
        self.devices.get(self.selected.selected() as usize)
    }

    fn maximum(&self, device: &Path) -> Option<u32> {
        self.maximum.get().or_else(|| {
            let maximum = value(device, "max_brightness").filter(|max| *max > 0);
            self.maximum.set(maximum);
            maximum
        })
    }

    fn level(&self) -> Option<i32> {
        let device = self.device()?;
        let current = value(device, "brightness");
        if current.is_none_or(|current| self.maximum.get().is_some_and(|max| current > max)) {
            self.maximum.set(None);
        }
        let current = u64::from(current?);
        let max = u64::from(self.maximum(device)?);
        Some(((current * 100 + max / 2) / max).min(100) as i32)
    }

    fn set(self: &Rc<Self>, level: i32) {
        let level = level.clamp(5, 100);
        self.displayed.set(None);
        self.internal.set(true);
        self.scale.set_value(f64::from(level));
        self.wheel.scale.set_value(f64::from(level));
        self.internal.set(false);
        if self.device().is_none() {
            return;
        }
        self.requested.set(Some(level));
        if self.running.replace(true) {
            return;
        }
        self.selected.set_sensitive(false);
        let brightness = self.clone();
        glib::spawn_future_local(async move {
            while let Some(level) = brightness.requested.take() {
                let Some(device) = brightness.device() else {
                    break;
                };
                let result = match brightness.maximum(device) {
                    Some(max) => write_level(device, max, level).await,
                    None => Err(tr("backlight-unavailable").to_string()),
                };
                brightness
                    .message
                    .set_text(result.as_ref().err().map_or("", String::as_str));
                brightness.message.set_visible(result.is_err());
            }
            brightness.selected.set_sensitive(true);
            brightness.running.set(false);
            brightness.update();
        });
    }

    fn update(&self) {
        let level = self.level();
        if self.displayed.replace(Some(level)) == Some(level) {
            return;
        }
        self.internal.set(true);
        self.presets.set_sensitive(level.is_some());
        self.scale.set_sensitive(level.is_some());
        self.wheel.scale.set_sensitive(level.is_some());
        if let Some(level) = level {
            self.scale.set_value(f64::from(level));
            self.wheel.scale.set_value(f64::from(level));
        }
        self.internal.set(false);
        let tooltip = level.map_or_else(
            || tr("backlight-unavailable").into(),
            |level| tr_format("screen-brightness-2", &[("level", format!("{}", level))]),
        );
        self.control.set_tooltip_text(Some(&tooltip));
        self.control.set_has_tooltip(
            !self.wheel.popup.is_visible()
                && !self.popup.upgrade().is_some_and(|popup| popup.is_visible()),
        );
    }
}
