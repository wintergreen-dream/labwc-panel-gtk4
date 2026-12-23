use super::{keyboard_popover_toggle, popover, popup_button, suppress_tooltip};
use crate::panel::i18n::{message as tr_format, text as tr};
use gtk::{glib, prelude::*};
use std::{cell::Cell, rc::Rc};

// Leave room for the popover's GTK padding and its margins at the screen edge.
const MAX_CONTENT_WIDTH: i32 = 320;

pub struct Tray {
    pub button: gtk::Button,
    pub rows: gtk::Box,
    pub popup: gtk::Popover,
    icons: gtk::SizeGroup,
}

impl Tray {
    pub fn new(window: &gtk::Window) -> Self {
        let button = popup_button(None);
        button.add_css_class("tray-toggle");
        button.add_css_class("panel-indicator");
        button.set_child(Some(&gtk::Image::from_icon_name("pan-up-symbolic")));
        button.set_tooltip_text(Some(tr("hidden-indicators")));
        button.update_property(&[gtk::accessible::Property::Label(tr("hidden-indicators"))]);
        let popup = popover(&button);
        popup.add_css_class("indicator-tray");
        suppress_tooltip(&button, &popup);
        let rows = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let scroll = gtk::ScrolledWindow::builder()
            .max_content_width(MAX_CONTENT_WIDTH)
            .max_content_height(360)
            .propagate_natural_height(true)
            .propagate_natural_width(true)
            .hscrollbar_policy(gtk::PolicyType::External)
            .child(&rows)
            .build();
        popup.set_child(Some(&scroll));
        let toggle = keyboard_popover_toggle(window, &popup);
        button.connect_clicked(move |_| toggle());
        Self {
            button,
            rows,
            popup,
            icons: gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal),
        }
    }

    pub fn row(&self, button: &gtk::Button, key: &str, name: &str) -> Row {
        let row = Row::new(button, key, name);
        self.icons.add_widget(&row.icon_cell);
        row
    }

    pub fn remove_row(&self, row: Row) {
        self.icons.remove_widget(&row.icon_cell);
        self.rows.remove(&row.widget);
        row.detach();
    }
}

pub struct Row {
    pub widget: gtk::Box,
    value: gtk::Label,
    show_value: Rc<Cell<bool>>,
    icon_cell: gtk::CenterBox,
    status_signal: (glib::Object, glib::SignalHandlerId),
    tray_icon: Option<gtk::Image>,
    square: Option<(gtk::Button, i32, i32, gtk::Align)>,
    panel_value: Option<(gtk::Label, bool)>,
}

impl Row {
    pub fn show_value(&self, show: bool) {
        self.show_value.set(show);
        self.value
            .set_visible(show && !self.value.text().is_empty());
    }

    pub fn resize(&self, height: i32) {
        if let Some((button, _, _, _)) = &self.square {
            button.set_size_request(height, height);
            button.set_valign(gtk::Align::Center);
        }
        reserve_value_width(&self.value, height);
    }

    fn detach(self) {
        self.status_signal.0.disconnect(self.status_signal.1);
        if let Some(icon) = self.tray_icon {
            icon.set_visible(false);
        }
        if let Some((label, visible)) = self.panel_value {
            label.set_visible(visible);
        }
        if let Some((button, width, height, align)) = self.square {
            button.set_size_request(width, height);
            button.set_valign(align);
        }
        self.icon_cell.set_center_widget(None::<&gtk::Widget>);
    }

    fn new(button: &gtk::Button, key: &str, name: &str) -> Self {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        row.add_css_class("tray-row");
        let icon_cell = gtk::CenterBox::new();
        icon_cell.add_css_class("tray-icon");
        icon_cell.set_center_widget(Some(button));
        row.append(&icon_cell);
        let action = gtk::Button::new();
        action.add_css_class("flat");
        action.add_css_class("tray-label");
        action.set_hexpand(true);
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let title = gtk::Label::new(Some(name));
        title.set_xalign(0.0);
        title.set_hexpand(true);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let value = gtk::Label::new(None);
        value.add_css_class("dim-label");
        value.set_xalign(1.0);
        value.set_ellipsize(gtk::pango::EllipsizeMode::End);
        line.append(&title);
        line.append(&value);
        action.set_child(Some(&line));
        row.append(&action);

        let weak = button.downgrade();
        action.connect_clicked(move |_| {
            if let Some(button) = weak.upgrade() {
                button.emit_clicked();
            }
        });
        button
            .bind_property("sensitive", &action, "sensitive")
            .sync_create()
            .build();
        let (tray_icon, panel_value) = match key {
            "clock" | "keyboard" => {
                let (icon, label) = super::text_indicator_parts(button);
                icon.set_visible(true);
                (Some(icon), Some(label))
            }
            "memory" => (
                None,
                button
                    .child()
                    .and_then(|box_| box_.last_child())
                    .and_downcast(),
            ),
            _ => (None, None),
        };
        let panel_value = panel_value.map(|label| {
            let visible = label.is_visible();
            label.set_visible(false);
            (label, visible)
        });
        let key_is_clock = key == "clock";
        let is_monitor = key == "memory";
        let has_tray_summary = matches!(key, "screenshot" | "clipboard" | "locking");
        let key = key.to_owned();
        let live_value = value.downgrade();
        let show_value = Rc::new(Cell::new(true));
        let show = show_value.clone();
        let update = move |button: &gtk::Button| {
            if let Some(value) = live_value.upgrade() {
                let text = status(button, &key);
                value.set_text(&text);
                reserve_value_width(&value, button.width_request());
                value.set_visible(show.get() && !text.is_empty());
            }
        };
        update(button);
        let status_signal =
            if let Some((label, _)) = panel_value.as_ref().filter(|_| key_is_clock || is_monitor) {
                let weak = button.downgrade();
                let signal = label.connect_notify_local(Some("label"), move |_, _| {
                    if let Some(button) = weak.upgrade() {
                        update(&button);
                    }
                });
                (label.clone().upcast(), signal)
            } else {
                let signal = button.connect_notify_local(
                    Some(if has_tray_summary {
                        "tray-summary"
                    } else {
                        "tooltip-text"
                    }),
                    move |button, _| update(button),
                );
                (button.clone().upcast(), signal)
            };
        Self {
            widget: row,
            value,
            show_value,
            icon_cell,
            status_signal,
            tray_icon,
            square: (key_is_clock || is_monitor).then(|| {
                (
                    button.clone(),
                    button.width_request(),
                    button.height_request(),
                    button.valign(),
                )
            }),
            panel_value,
        }
    }
}

fn reserve_value_width(value: &gtk::Label, icon_width: i32) {
    // The title can shrink to an ellipsis. Reserve its slot, the gap, and the button padding.
    let max_width = MAX_CONTENT_WIDTH - icon_width.clamp(24, 128) - 64;
    let width = value
        .create_pango_layout(Some(&value.text()))
        .pixel_size()
        .0;
    value.set_width_request(width.min(max_width));
}

fn status(button: &gtk::Button, key: &str) -> String {
    let tooltip = button.tooltip_text().unwrap_or_default();
    let text = tooltip.lines().next().unwrap_or("");
    match key {
        "clock" => super::text_indicator_parts(button).1.text().into(),
        "brightness" => text
            .strip_prefix(tr("screen-brightness-3"))
            .unwrap_or(text)
            .into(),
        "volume" => {
            let mut fields = text.rsplit(" · ");
            match fields.next() {
                Some(value) if value == tr("muted-2") => tr_format(
                    "muted-3",
                    &[("a1", format!("{}", fields.next().unwrap_or("")))],
                ),
                Some(value) if value == tr("audio-output-unavailable") => tr("unavailable").into(),
                Some(level) => level.into(),
                None => String::new(),
            }
        }
        "battery" => {
            let summary = text.split(" · ").next().unwrap_or(text);
            summary
                .strip_prefix(tr("battery-2"))
                .unwrap_or(summary)
                .into()
        }
        "wifi" => text
            .strip_prefix("Wi-Fi · ")
            .or_else(|| text.strip_prefix("Wi-Fi "))
            .unwrap_or(text)
            .into(),
        "bluetooth" => text.strip_prefix("Bluetooth ").unwrap_or(text).into(),
        "keyboard" => {
            if text == tr("current-keyboard-layout-is-not-known-yet") || text.is_empty() {
                tr("unknown").into()
            } else {
                text.into()
            }
        }
        "memory" => button
            .child()
            .and_then(|box_| box_.last_child())
            .and_downcast::<gtk::Label>()
            .map_or_else(|| text.into(), |label| label.text().into()),
        "theme" => match text {
            value if value == tr("switch-to-light-theme") => tr("dark-2").into(),
            value if value == tr("switch-to-dark-theme") => tr("light").into(),
            _ => text.into(),
        },
        "displays" | "notifications" => String::new(),
        "screenshot" | "clipboard" | "locking" => button
            .downcast_ref::<super::PanelButton>()
            .map_or_else(String::new, |button| button.tray_summary()),
        _ => text.into(),
    }
}

pub struct PlacementMenu {
    popup: gtk::Popover,
    toggle: Rc<dyn Fn()>,
    gesture: gtk::GestureClick,
}

impl PlacementMenu {
    pub fn new(
        button: &gtk::Button,
        window: &gtk::Window,
        change: impl Fn(bool) + 'static,
    ) -> Self {
        let popup = popover(button);
        let action = gtk::Button::with_label(tr("hide-from-panel"));
        action.add_css_class("flat");
        popup.set_child(Some(&action));
        let weak = popup.downgrade();
        let change = Rc::new(change);
        action.connect_clicked(move |_| {
            if let Some(popup) = weak.upgrade() {
                let in_tray = enclosing_popup(&popup).is_none();
                popup.popdown();
                let change = change.clone();
                glib::idle_add_local_once(move || change(in_tray));
            }
        });
        let activate = keyboard_popover_toggle(window, &popup);
        let weak = popup.downgrade();
        let label = action.downgrade();
        let toggle: Rc<dyn Fn()> = Rc::new(move || {
            if let (Some(popup), Some(label)) = (weak.upgrade(), label.upgrade()) {
                label.set_label(if enclosing_popup(&popup).is_some() {
                    tr("show-on-panel-2")
                } else {
                    tr("hide-from-panel")
                });
                activate();
            }
        });
        let gesture = Self::connect(button, toggle.clone());
        Self {
            popup,
            toggle,
            gesture,
        }
    }

    fn connect(target: &impl IsA<gtk::Widget>, toggle: Rc<dyn Fn()>) -> gtk::GestureClick {
        let click = super::gesture(3);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        click.connect_pressed(move |click, _, x, y| {
            if let Some(widget) = click.widget()
                && x >= 0.0
                && x < f64::from(widget.width())
                && y >= 0.0
                && y < f64::from(widget.height())
            {
                click.set_state(gtk::EventSequenceState::Claimed);
                toggle();
            }
        });
        target.add_controller(click.clone());
        click
    }

    pub fn attach_to_row(&self, row: &gtk::Box) {
        Self::connect(row, self.toggle.clone());
    }

    pub fn remove(self, target: &gtk::Widget) {
        self.popup.popdown();
        self.popup.unparent();
        target.remove_controller(&self.gesture);
    }
}

pub fn enclosing_popup(widget: &impl IsA<gtk::Widget>) -> Option<gtk::Popover> {
    widget
        .parent()?
        .ancestor(gtk::Popover::static_type())
        .and_downcast::<gtk::Popover>()
        .filter(|popup| popup.has_css_class("indicator-tray"))
}
