use gtk::{gdk, glib, prelude::*};

#[derive(Clone, glib::Boxed)]
#[boxed_type(name = "LabwcPanelIndicatorDrag")]
struct Indicator {
    id: String,
    from_tray: bool,
}

pub fn source(widget: &gtk::Widget, id: &str, tray: &super::tray::Tray) -> gtk::DragSource {
    let source = gtk::DragSource::builder()
        .button(1)
        .actions(gdk::DragAction::MOVE)
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();
    let id = id.to_owned();
    source.connect_prepare(move |source, _, _| {
        let widget = source.widget()?;
        let indicator = Indicator {
            id: id.clone(),
            from_tray: super::tray::enclosing_popup(&widget).is_some(),
        };
        Some(gdk::ContentProvider::for_value(&indicator.to_value()))
    });
    let arrow = tray.button.downgrade();
    let popup = tray.popup.downgrade();
    source.connect_drag_begin(move |source, _| {
        if let Some(arrow) = arrow.upgrade() {
            arrow.set_visible(true);
        }
        if let Some(widget) = source.widget() {
            let icon = gtk::WidgetPaintable::new(Some(&widget)).current_image();
            source.set_icon(Some(&icon), widget.width() / 2, widget.height() / 2);
            if super::tray::enclosing_popup(&widget).is_some() {
                let popup = popup.clone();
                // Start the Wayland drag before releasing the popover grab.
                glib::idle_add_local_once(move || {
                    if let Some(popup) = popup.upgrade() {
                        popup.popdown();
                    }
                });
            }
        }
    });
    let arrow = tray.button.downgrade();
    let rows = tray.rows.downgrade();
    source.connect_drag_end(move |_, _, _| {
        if let (Some(arrow), Some(rows)) = (arrow.upgrade(), rows.upgrade()) {
            arrow.set_visible(rows.first_child().is_some());
        }
    });
    widget.add_controller(source.clone());
    source
}

pub fn target(
    widget: &impl IsA<gtk::Widget>,
    to_tray: bool,
    moved: impl Fn(&str, bool) -> bool + 'static,
) {
    let target = gtk::DropTarget::new(Indicator::static_type(), gdk::DragAction::MOVE);
    target.set_preload(true);
    let hover = move |target: &gtk::DropTarget, _: f64, _: f64| {
        let accepted = target
            .value_as::<Indicator>()
            .is_some_and(|data| data.from_tray != to_tray);
        if let Some(widget) = target.widget() {
            if accepted {
                widget.add_css_class("indicator-drop-target");
            } else {
                widget.remove_css_class("indicator-drop-target");
            }
        }
        if accepted {
            gdk::DragAction::MOVE
        } else {
            gdk::DragAction::empty()
        }
    };
    target.connect_enter(hover);
    target.connect_motion(hover);
    target.connect_leave(clear_target);
    target.connect_drop(move |target, value, _, _| {
        clear_target(target);
        value
            .get::<Indicator>()
            .is_ok_and(|data| data.from_tray != to_tray && moved(&data.id, to_tray))
    });
    widget.add_controller(target);
}

fn clear_target(target: &gtk::DropTarget) {
    if let Some(widget) = target.widget() {
        widget.remove_css_class("indicator-drop-target");
    }
}
