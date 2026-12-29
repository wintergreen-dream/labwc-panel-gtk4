use gtk::{glib, prelude::*};
use std::{cell::Cell, rc::Rc, time::Duration};

const SHOW_DELAY: Duration = Duration::from_millis(500);
const VISIBLE_FOR: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Hint {
    timer: Cell<Option<glib::SourceId>>,
    popup: glib::WeakRef<gtk::Popover>,
}

impl Hint {
    fn hide(&self) {
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
        if let Some(popup) = self.popup.upgrade() {
            popup.popdown();
        }
    }

    fn show(&self, button: &gtk::Button, text: &str) {
        let popup = self.popup.upgrade().unwrap_or_else(|| {
            let popup = passive_popup(button);
            let label = gtk::Label::new(None);
            label.set_wrap(true);
            label.set_max_width_chars(48);
            label.set_xalign(0.0);
            popup.set_child(Some(&label));
            self.popup.set(Some(&popup));
            popup
        });
        if let Some(label) = popup.child().and_downcast::<gtk::Label>() {
            label.set_text(text);
        }
        popup.popup();
    }
}

pub(super) fn passive_popup(button: &gtk::Button) -> gtk::Popover {
    let popup = super::popover(button);
    popup.add_css_class("labwc-panel-tooltip");
    popup.set_autohide(false);
    popup.set_can_target(false);
    popup.set_focusable(false);
    // Let Wayland deliver motion to the window underneath the tooltip.
    popup.connect_realize(|popup| {
        if let Some(surface) = popup.surface() {
            surface.set_input_region(&gtk::cairo::Region::create());
        }
    });
    popup
}

pub fn attach(button: &gtk::Button) {
    let hint = Rc::new(Hint::default());
    let weak = button.downgrade();
    let motion = gtk::EventControllerMotion::new();
    let enter = hint.clone();
    motion.connect_enter(move |motion, _, _| {
        enter.hide();
        let weak = weak.clone();
        let pointer = motion.downgrade();
        let active = enter.clone();
        enter
            .timer
            .set(Some(glib::timeout_add_local_once(SHOW_DELAY, move || {
                active.timer.take();
                let (Some(button), Some(pointer)) = (weak.upgrade(), pointer.upgrade()) else {
                    return;
                };
                if !pointer.contains_pointer() || !button.is_mapped() || !button.has_tooltip() {
                    return;
                }
                if let Some(text) = button.tooltip_text().filter(|text| !text.is_empty()) {
                    active.show(&button, &text);
                    let expire = active.clone();
                    active
                        .timer
                        .set(Some(glib::timeout_add_local_once(VISIBLE_FOR, move || {
                            expire.timer.take();
                            expire.hide();
                        })));
                }
            })));
    });
    let leave = hint.clone();
    motion.connect_leave(move |_| leave.hide());
    button.add_controller(motion);

    // Keep GTK's keyboard tooltips available and use a single pointer tooltip.
    button.connect_query_tooltip(|button, _, _, keyboard, _| {
        if !keyboard {
            button.stop_signal_emission_by_name("query-tooltip");
        }
        false
    });
    let click = super::gesture(0);
    click.set_propagation_phase(gtk::PropagationPhase::Capture);
    let pressed = hint.clone();
    click.connect_pressed(move |_, _, _, _| pressed.hide());
    button.add_controller(click);
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
    let scrolling = hint.clone();
    scroll.connect_scroll(move |_, _, _| {
        scrolling.hide();
        glib::Propagation::Proceed
    });
    button.add_controller(scroll);
    let suppressed = hint.clone();
    button.connect_notify_local(Some("has-tooltip"), move |button, _| {
        if !button.has_tooltip() {
            suppressed.hide();
        }
    });
    button.connect_unmap(move |_| hint.hide());
}
