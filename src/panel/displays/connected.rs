use gtk::glib;
use std::{
    cell::{Cell, RefCell},
    error::Error,
    os::fd::{AsFd, AsRawFd},
    rc::Rc,
};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, event_created_child,
    globals::{GlobalListContents, registry_queue_init},
    protocol::wl_registry::WlRegistry,
};
use wayland_protocols_wlr::output_management::v1::client::{
    zwlr_output_head_v1::{self as head, ZwlrOutputHeadV1 as Head},
    zwlr_output_manager_v1::{self as manager, ZwlrOutputManagerV1 as Manager},
    zwlr_output_mode_v1::{self as mode, ZwlrOutputModeV1 as Mode},
};

struct State {
    changed: bool,
    notify: Box<dyn Fn()>,
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wayland_client::protocol::wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<Manager, ()> for State {
    fn event(
        state: &mut Self,
        _: &Manager,
        event: manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            manager::Event::Head { .. } => state.changed = true,
            manager::Event::Done { .. } if std::mem::take(&mut state.changed) => (state.notify)(),
            _ => {}
        }
    }

    event_created_child!(State, Manager, [manager::EVT_HEAD_OPCODE => (Head, ())]);
}

impl Dispatch<Head, ()> for State {
    fn event(
        state: &mut Self,
        head: &Head,
        event: head::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let head::Event::Finished = event {
            state.changed = true;
            if head.version() >= 3 {
                head.release();
            }
        }
    }

    event_created_child!(State, Head, [head::EVT_MODE_OPCODE => (Mode, ())]);
}

impl Dispatch<Mode, ()> for State {
    fn event(
        _: &mut Self,
        mode: &Mode,
        event: mode::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let mode::Event::Finished = event
            && mode.version() >= 3
        {
            mode.release();
        }
    }
}

pub(super) struct Watch(Rc<Cell<Option<glib::SourceId>>>);

impl Watch {
    pub fn new(notify: impl Fn() + 'static) -> Result<Self, Box<dyn Error>> {
        let connection = Connection::connect_to_env()?;
        let (globals, mut queue) = registry_queue_init::<State>(&connection)?;
        let _manager: Manager = globals.bind(&queue.handle(), 1..=4, ())?;
        connection.flush()?;
        let state = RefCell::new(State {
            changed: true,
            notify: Box::new(notify),
        });
        let watch = Rc::new(Cell::new(None));
        let weak = Rc::downgrade(&watch);
        watch.set(Some(glib::source::unix_fd_add_local(
            connection.as_fd().as_raw_fd(),
            glib::IOCondition::IN | glib::IOCondition::HUP | glib::IOCondition::ERR,
            move |_, flags| {
                let failed = flags.intersects(glib::IOCondition::HUP | glib::IOCondition::ERR)
                    || queue.prepare_read().is_some_and(|read| {
                        read.read().is_err_and(|error| {
                            !matches!(error,
                            wayland_client::backend::WaylandError::Io(error)
                                if error.kind() == std::io::ErrorKind::WouldBlock)
                        })
                    })
                    || queue.dispatch_pending(&mut state.borrow_mut()).is_err()
                    || connection.flush().is_err();
                if failed {
                    if let Some(watch) = weak.upgrade() {
                        watch.take();
                    }
                    glib::ControlFlow::Break
                } else {
                    glib::ControlFlow::Continue
                }
            },
        )));
        Ok(Self(watch))
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(source) = self.0.take() {
            source.remove();
        }
    }
}
