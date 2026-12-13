use gtk::{gdk, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

struct Slot {
    previous: Option<gtk::Widget>,
    marker: gtk::Widget,
    class: &'static str,
}

pub struct TaskDrag {
    tasks: glib::WeakRef<gtk::Box>,
    adjustment: Option<gtk::Adjustment>,
    source: glib::WeakRef<gtk::Button>,
    marker: RefCell<Option<(gtk::Widget, &'static str)>>,
    pointer_x: Cell<Option<f64>>,
    scrolling: Cell<bool>,
}

impl TaskDrag {
    pub fn attach(
        tasks: &gtk::Box,
        adjustment: Option<&gtk::Adjustment>,
        before_move: impl Fn(usize, usize) -> bool + 'static,
    ) -> Rc<Self> {
        let state = Rc::new(Self {
            tasks: tasks.downgrade(),
            adjustment: adjustment.cloned(),
            source: glib::WeakRef::new(),
            marker: RefCell::new(None),
            pointer_x: Cell::new(None),
            scrolling: Cell::new(false),
        });
        let target = gtk::DropTarget::new(gtk::Button::static_type(), gdk::DragAction::MOVE);
        let weak = Rc::downgrade(&state);
        let motion = move |_: &gtk::DropTarget, x: f64, _: f64| {
            weak.upgrade()
                .filter(|state| state.motion(x))
                .map_or(gdk::DragAction::empty(), |_| gdk::DragAction::MOVE)
        };
        target.connect_enter(motion.clone());
        target.connect_motion(motion);
        let weak = Rc::downgrade(&state);
        target.connect_leave(move |_| {
            if let Some(state) = weak.upgrade() {
                state.clear_target();
            }
        });
        let weak = Rc::downgrade(&state);
        target.connect_drop(move |_, value, x, _| {
            let Some(state) = weak.upgrade() else {
                return false;
            };
            state.clear_target();
            let (Some(tasks), Some(source), Ok(dropped)) = (
                state.tasks.upgrade(),
                state.source.upgrade(),
                value.get::<gtk::Button>(),
            ) else {
                return false;
            };
            if dropped != source || source.parent().as_ref() != Some(tasks.upcast_ref()) {
                return false;
            }
            if let Some(slot) = Self::slot(&tasks, &source, x) {
                let index = |widget: &gtk::Widget| {
                    std::iter::successors(widget.prev_sibling(), gtk::Widget::prev_sibling).count()
                };
                let from = index(source.upcast_ref());
                let to = slot.previous.as_ref().map_or(0, |previous| {
                    let after = index(previous);
                    after + usize::from(after < from)
                });
                if !before_move(from, to) {
                    return false;
                }
                tasks.reorder_child_after(&source, slot.previous.as_ref());
            }
            true
        });
        tasks.add_controller(target);
        state
    }

    pub fn bind(self: &Rc<Self>, button: &gtk::Button, on_begin: impl Fn() + 'static) {
        let drag = gtk::DragSource::builder()
            .actions(gdk::DragAction::MOVE)
            .button(1)
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let weak_button = button.downgrade();
        drag.connect_prepare(move |_, _, _| {
            let button = weak_button.upgrade()?;
            Some(gdk::ContentProvider::for_value(&button.to_value()))
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_begin(move |drag, _| {
            let (Some(state), Some(button)) =
                (weak.upgrade(), drag.widget().and_downcast::<gtk::Button>())
            else {
                return;
            };
            on_begin();
            button.set_has_tooltip(false);
            state.source.set(Some(&button));
            let preview = gtk::WidgetPaintable::new(Some(&button));
            drag.set_icon(Some(&preview), button.width() / 2, button.height() / 2);
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_end(move |drag, _, _| {
            if let Some(state) = weak.upgrade() {
                state.clear_target();
                state.source.set(None);
            }
            if let Some(button) = drag.widget().and_downcast::<gtk::Button>() {
                button.set_has_tooltip(true);
            }
        });
        button.add_controller(drag);
    }

    pub fn is_dragging(&self) -> bool {
        self.source.upgrade().is_some()
    }

    fn motion(self: &Rc<Self>, x: f64) -> bool {
        let (Some(tasks), Some(source)) = (self.tasks.upgrade(), self.source.upgrade()) else {
            return false;
        };
        if source.parent().as_ref() != Some(tasks.upcast_ref()) {
            return false;
        }
        self.mark(Self::slot(&tasks, &source, x));
        let Some(adjustment) = &self.adjustment else {
            return true;
        };
        self.pointer_x.set(Some(x - adjustment.value()));
        if adjustment.upper() - adjustment.lower() > adjustment.page_size()
            && !self.scrolling.replace(true)
        {
            let weak = Rc::downgrade(self);
            let adjustment = adjustment.clone();
            tasks.add_tick_callback(move |tasks, _| {
                let Some(state) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let (Some(x), Some(source)) = (state.pointer_x.get(), state.source.upgrade())
                else {
                    state.scrolling.set(false);
                    return glib::ControlFlow::Break;
                };
                if source.parent().as_ref() != Some(tasks.upcast_ref()) {
                    state.clear_target();
                    state.scrolling.set(false);
                    return glib::ControlFlow::Break;
                }
                let edge = 26.0_f64.min(adjustment.page_size() / 3.0);
                let delta = if x < edge {
                    -5.0
                } else if x > adjustment.page_size() - edge {
                    5.0
                } else {
                    0.0
                };
                let previous = adjustment.value();
                if delta != 0.0 {
                    adjustment.set_value(previous + delta);
                    if adjustment.value() != previous {
                        state.mark(Self::slot(tasks, &source, x + adjustment.value()));
                    }
                }
                glib::ControlFlow::Continue
            });
        }
        true
    }

    fn slot(tasks: &gtk::Box, source: &gtk::Button, x: f64) -> Option<Slot> {
        let rtl = tasks.direction() == gtk::TextDirection::Rtl;
        let mut previous = None;
        let mut next = None;
        let mut sibling = tasks.first_child();
        while let Some(widget) = sibling {
            sibling = widget.next_sibling();
            if widget == *source {
                continue;
            }
            let bounds = widget.compute_bounds(tasks)?;
            let midpoint = f64::from(bounds.x() + bounds.width() / 2.0);
            if if rtl { x > midpoint } else { x < midpoint } {
                next = Some(widget);
                break;
            }
            previous = Some(widget);
        }
        if previous == source.prev_sibling() {
            return None;
        }
        let (marker, left) = match next {
            Some(next) => (next, !rtl),
            None => (previous.clone()?, rtl),
        };
        Some(Slot {
            previous,
            marker,
            class: if left { "insert-left" } else { "insert-right" },
        })
    }

    fn mark(&self, slot: Option<Slot>) {
        let next = slot.map(|slot| (slot.marker, slot.class));
        let mut marker = self.marker.borrow_mut();
        if *marker == next {
            return;
        }
        if let Some((button, class)) = marker.take() {
            button.remove_css_class(class);
        }
        if let Some((button, class)) = &next {
            button.add_css_class(class);
        }
        *marker = next;
    }

    fn clear_target(&self) {
        self.pointer_x.set(None);
        self.mark(None);
    }
}

/// Raise the destination window while the drag is still owned by the file manager.
pub fn bind_file_hover(button: &gtk::Button, activate: impl Fn() + 'static) {
    const HOVER_CLASS: &str = "drag-file-hover";
    let motion = gtk::DropControllerMotion::new();
    motion.set_propagation_phase(gtk::PropagationPhase::Capture);
    let timeout = Rc::new(Cell::new(None::<glib::SourceId>));
    let activate = Rc::new(activate);
    let pending = timeout.clone();
    motion.connect_enter(move |controller, _, _| {
        let file_drag = controller
            .drop()
            .is_some_and(|drop| drop.formats().contain_mime_type("text/uri-list"));
        if !file_drag {
            return;
        }
        let Some(button) = controller.widget() else {
            return;
        };
        button.add_css_class(HOVER_CLASS);
        if let Some(id) = pending.take() {
            id.remove();
        }
        let weak = controller.downgrade();
        let pending_for_tick = pending.clone();
        let activate = activate.clone();
        pending.set(Some(glib::timeout_add_local_once(
            Duration::from_millis(400),
            move || {
                pending_for_tick.take();
                if weak.upgrade().is_some_and(|controller| {
                    controller.contains_pointer() && controller.drop().is_some()
                }) {
                    activate();
                }
            },
        )));
    });
    let cancel = move |widget: &gtk::Widget| {
        if let Some(id) = timeout.take() {
            id.remove();
        }
        widget.remove_css_class(HOVER_CLASS);
    };
    let leave = cancel.clone();
    motion.connect_leave(move |controller| {
        if let Some(widget) = controller.widget() {
            leave(&widget);
        }
    });
    button.connect_unmap(move |button| cancel(button.upcast_ref()));
    button.add_controller(motion);
}
