use gtk::{gdk, prelude::*};
use std::{cell::RefCell, rc::Rc};

pub fn bind(row: &gtk::ListBoxRow) {
    let source = gtk::DragSource::builder()
        .button(1)
        .actions(gdk::DragAction::MOVE)
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();
    source.connect_prepare(|source, _, _| {
        let row = source.widget()?.downcast::<gtk::ListBoxRow>().ok()?;
        Some(gdk::ContentProvider::for_value(&row.to_value()))
    });
    source.connect_drag_begin(|source, _| {
        if let Some(row) = source.widget() {
            let preview = gtk::WidgetPaintable::new(Some(&row));
            source.set_icon(Some(&preview), 12, row.height() / 2);
        }
    });
    row.add_controller(source);
}

pub fn attach(list: &gtk::ListBox, moved: impl Fn(usize, usize) -> bool + 'static) {
    let target = gtk::DropTarget::new(gtk::ListBoxRow::static_type(), gdk::DragAction::MOVE);
    target.set_preload(true);
    let marker = Rc::new(RefCell::new(None));
    let motion = {
        let marker = marker.clone();
        move |target: &gtk::DropTarget, _: f64, y: f64| {
            let Some(list) = target.widget().and_downcast::<gtk::ListBox>() else {
                return gdk::DragAction::empty();
            };
            let Some(source) = target.value_as::<gtk::ListBoxRow>() else {
                return gdk::DragAction::empty();
            };
            let accepted = source.parent().as_ref() == Some(list.upcast_ref());
            mark(
                &marker,
                if accepted {
                    slot(&list, &source, y)
                } else {
                    None
                },
            );
            if accepted {
                gdk::DragAction::MOVE
            } else {
                gdk::DragAction::empty()
            }
        }
    };
    target.connect_enter(motion.clone());
    target.connect_motion(motion);
    let leave = marker.clone();
    target.connect_leave(move |_| mark(&leave, None));
    target.connect_drop(move |target, value, _, y| {
        mark(&marker, None);
        let (Some(list), Ok(source)) = (
            target.widget().and_downcast::<gtk::ListBox>(),
            value.get::<gtk::ListBoxRow>(),
        ) else {
            return false;
        };
        if source.parent().as_ref() != Some(list.upcast_ref()) {
            return false;
        }
        let Some((row, class)) = slot(&list, &source, y) else {
            return true;
        };
        let from = source.index();
        let boundary = row.index() + i32::from(class == "drop-after");
        let next = boundary - i32::from(from < boundary);
        moved(from as usize, next as usize)
    });
    list.add_controller(target);
}

type Marker = Option<(gtk::ListBoxRow, &'static str)>;

fn slot(list: &gtk::ListBox, source: &gtk::ListBoxRow, y: f64) -> Marker {
    let mut last = None;
    let mut children = list.first_child();
    while let Some(widget) = children {
        children = widget.next_sibling();
        let row = widget.downcast::<gtk::ListBoxRow>().ok()?;
        if row == *source {
            continue;
        }
        let bounds = row.compute_bounds(list)?;
        if y < f64::from(bounds.y() + bounds.height() / 2.0) {
            return Some((row, "drop-before"));
        }
        last = Some(row);
    }
    last.map(|row| (row, "drop-after"))
}

fn mark(marker: &RefCell<Marker>, next: Marker) {
    let mut marker = marker.borrow_mut();
    if *marker == next {
        return;
    }
    if let Some((row, class)) = marker.take() {
        row.remove_css_class(class);
    }
    if let Some((row, class)) = &next {
        row.add_css_class(class);
    }
    *marker = next;
}
