pub mod battery;
pub mod bluetooth;
pub mod brightness;
pub mod clipboard;
pub mod monitor;
pub mod notifications;
mod power_profiles;
pub mod screenshot;
pub mod volume;
pub mod wifi;

use super::{panel_icon, popover, popup_button};
use gtk::{glib, prelude::*};
use std::{cell::RefCell, time::Duration};

pub(super) fn button(
    height: i32,
    class: &str,
    icon: &str,
    tooltip: &str,
) -> (gtk::Button, gtk::Image) {
    let button = popup_button(None);
    button.add_css_class("system-module");
    button.add_css_class(class);
    button.set_size_request(height, -1);
    button.set_tooltip_text(Some(tooltip));
    let image = panel_icon(height, 24);
    image.set_icon_name(Some(icon));
    button.set_child(Some(&image));
    (button, image)
}

fn scroll(button: &gtk::Button, change: impl Fn(i32) + 'static) {
    let flags =
        gtk::EventControllerScrollFlags::VERTICAL | gtk::EventControllerScrollFlags::DISCRETE;
    let controller = gtk::EventControllerScroll::new(flags);
    controller.connect_scroll(move |_, _, dy| {
        if dy != 0.0 {
            change((-dy).round().clamp(-20.0, 20.0) as i32);
        }
        glib::Propagation::Stop
    });
    button.add_controller(controller);
}

fn volume_scale(min: f64) -> gtk::Scale {
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, min, 100.0, 1.0);
    scale.set_draw_value(true);
    scale.set_value_pos(gtk::PositionType::Right);
    scale.set_format_value_func(|_, value| format!("{value:.0}%"));
    scale.set_size_request(180, -1);
    scale
}

pub(super) fn popup_body(popup: &gtk::Popover) -> gtk::Box {
    let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
    body.set_margin_start(8);
    body.set_margin_end(8);
    body.set_margin_top(6);
    body.set_margin_bottom(6);
    popup.set_child(Some(&body));
    body
}

pub(super) fn popup_heading(title: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(title));
    label.add_css_class("labwc-popup-heading");
    label.set_xalign(0.0);
    label
}

fn slider(popup: &gtk::Popover, title: &str, min: f64) -> gtk::Scale {
    let scale = volume_scale(min);
    let body = popup_body(popup);
    body.append(&popup_heading(title));
    body.append(&scale);
    scale
}

struct WheelSlider {
    scale: gtk::Scale,
    popup: gtk::Popover,
    timer: RefCell<Option<glib::SourceId>>,
}

impl WheelSlider {
    fn new(button: &gtk::Button, name: &str, title: &str, min: f64) -> Self {
        let popup = popover(button);
        popup.set_widget_name(name);
        popup.set_autohide(false);
        super::suppress_tooltip(button, &popup);
        let scale = slider(&popup, title, min);
        scale.set_focusable(false);
        Self {
            scale,
            popup,
            timer: RefCell::new(None),
        }
    }

    fn schedule_hide(&self) {
        self.cancel_timer();
        let popup = self.popup.downgrade();
        let timer = glib::timeout_add_local_once(Duration::from_millis(1800), move || {
            if let Some(popup) = popup.upgrade() {
                popup.popdown();
            }
        });
        self.timer.replace(Some(timer));
    }

    fn show(&self) {
        self.popup.popup();
        self.schedule_hide();
    }

    fn cancel_timer(&self) {
        if let Some(timer) = self.timer.take()
            && let Some(source) = glib::MainContext::default().find_source_by_id(&timer)
        {
            source.destroy();
        }
    }
}

impl Drop for WheelSlider {
    fn drop(&mut self) {
        self.cancel_timer();
    }
}
