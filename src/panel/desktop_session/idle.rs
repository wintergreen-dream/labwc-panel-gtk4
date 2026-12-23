use super::{request_lock, request_suspend};
use crate::panel::i18n::{message as tr_format, text as tr};
use gtk::glib;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    error::Error,
    os::fd::{AsFd, AsRawFd},
    rc::Rc,
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, delegate_noop,
    protocol::{
        wl_registry::{self, WlRegistry},
        wl_seat::WlSeat,
    },
};
use wayland_protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1::{self, ExtIdleNotificationV1},
    ext_idle_notifier_v1::ExtIdleNotifierV1,
};

const IDLE_PROBE: Duration = Duration::from_secs(1);

enum Timer {
    Activity,
    Lock,
    Suspend,
}

struct State {
    lock: u32,
    suspend: u32,
    idle_since: Option<Instant>,
    lock_elapsed: bool,
    notifier: Option<ExtIdleNotifierV1>,
    registry: HashMap<u32, (String, u32)>,
    seat: Option<(u32, WlSeat)>,
    notifications: Vec<ExtIdleNotificationV1>,
    pending_suspend: Option<glib::JoinHandle<()>>,
}

impl State {
    fn cancel_pending_suspend(&mut self) {
        if let Some(request) = self.pending_suspend.take() {
            request.abort();
        }
    }

    fn bind_global(
        &mut self,
        registry: &WlRegistry,
        name: u32,
        interface: &str,
        version: u32,
        queue: &QueueHandle<Self>,
    ) {
        if interface == "wl_seat" && self.seat.is_none() {
            let Some(notifier) = &self.notifier else {
                return;
            };
            let seat: WlSeat = registry.bind(name, version.min(7), queue, ());
            for (minutes, action) in [(self.lock, Timer::Lock), (self.suspend, Timer::Suspend)] {
                if minutes != 0 {
                    self.notifications.push(notifier.get_idle_notification(
                        minutes * 60_000,
                        &seat,
                        queue,
                        action,
                    ));
                }
            }
            // The protocol reports transitions rather than the duration of inactivity.
            if self.lock > 0 {
                self.notifications.push(notifier.get_idle_notification(
                    IDLE_PROBE.as_millis() as u32,
                    &seat,
                    queue,
                    Timer::Activity,
                ));
            }
            self.seat = Some((name, seat));
        }
    }
}

impl Dispatch<WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => {
                if interface == "ext_idle_notifier_v1" {
                    state.notifier = Some(registry.bind(name, 1, queue, ()));
                }
                state.bind_global(registry, name, &interface, version, queue);
                state.registry.insert(name, (interface, version));
            }
            wl_registry::Event::GlobalRemove { name } => {
                state.registry.remove(&name);
                if state
                    .seat
                    .as_ref()
                    .is_some_and(|(seat_name, _)| *seat_name == name)
                {
                    state.cancel_pending_suspend();
                    state.idle_since = None;
                    state.lock_elapsed = false;
                    for event in state.notifications.drain(..) {
                        event.destroy();
                    }
                    if let Some((_, seat)) =
                        state.seat.take().filter(|(_, seat)| seat.version() >= 5)
                    {
                        seat.release();
                    }
                    if let Some((&name, (_, version))) = state
                        .registry
                        .iter()
                        .find(|(_, (interface, _))| interface == "wl_seat")
                    {
                        state.bind_global(registry, name, "wl_seat", *version, queue);
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtIdleNotificationV1, Timer> for State {
    fn event(
        state: &mut Self,
        _: &ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        timer: &Timer,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use ext_idle_notification_v1::Event::{Idled, Resumed};

        match (timer, event) {
            (Timer::Activity, Idled) => {
                state.idle_since = Instant::now().checked_sub(IDLE_PROBE);
            }
            (Timer::Activity, Resumed) => state.idle_since = None,
            (Timer::Lock, Resumed) => state.lock_elapsed = false,
            (Timer::Lock, Idled) => {
                state.lock_elapsed = true;
                if let Err(error) = request_lock() {
                    eprintln!(
                        "{}",
                        tr_format("automatic-lock", &[("error", format!("{}", error))])
                    );
                }
            }
            (Timer::Suspend, Idled) => {
                state.cancel_pending_suspend();
                state.pending_suspend = Some(glib::spawn_future_local(async {
                    if let Err(error) = request_suspend(false).await {
                        eprintln!(
                            "{}",
                            tr_format("suspend-on-idle", &[("error", format!("{}", error))])
                        );
                    }
                }));
            }
            (Timer::Suspend, Resumed) => state.cancel_pending_suspend(),
            _ => {}
        }
    }
}

delegate_noop!(State: ignore WlSeat);
delegate_noop!(State: ignore ExtIdleNotifierV1);

pub(super) struct Idle {
    state: Rc<RefCell<State>>,
    watch: Rc<Cell<Option<glib::SourceId>>>,
}

impl Idle {
    pub(super) fn remaining_to_lock(&self) -> Option<Duration> {
        let state = self.state.borrow();
        if state.lock == 0 || state.seat.is_none() || state.lock_elapsed {
            return None;
        }
        let elapsed = state.idle_since.map_or(Duration::ZERO, |since| since.elapsed());
        Duration::from_secs(u64::from(state.lock) * 60).checked_sub(elapsed)
    }

    pub(super) fn start(lock: u32, suspend: u32) -> Result<Self, Box<dyn Error>> {
        let connection = Connection::connect_to_env()?;
        let mut queue = connection.new_event_queue();
        let registry = connection.display().get_registry(&queue.handle(), ());
        let mut state = State {
            lock,
            suspend,
            idle_since: None,
            lock_elapsed: false,
            notifier: None,
            registry: HashMap::new(),
            seat: None,
            notifications: Vec::new(),
            pending_suspend: None,
        };
        queue.roundtrip(&mut state)?;
        if state.notifier.is_none() {
            return Err(tr("the-compositor-does-not-provide-ext-idle-notify").into());
        }
        for (name, (interface, version)) in state.registry.clone() {
            state.bind_global(&registry, name, &interface, version, &queue.handle());
        }
        connection.flush()?;
        let state = Rc::new(RefCell::new(state));
        let watch = Rc::new(Cell::new(None));
        let weak_state = Rc::downgrade(&state);
        let flag = Rc::downgrade(&watch);
        let display = connection.clone();
        watch.set(Some(glib::source::unix_fd_add_local(
            display.as_fd().as_raw_fd(), glib::IOCondition::IN | glib::IOCondition::HUP | glib::IOCondition::ERR,
            move |_, flags| {
                let Some(state) = weak_state.upgrade() else { return glib::ControlFlow::Break };
                let closed = flags.intersects(glib::IOCondition::HUP | glib::IOCondition::ERR);
                let failed = !closed && queue.prepare_read().is_some_and(|read| {
                    read.read().is_err_and(|error| !matches!(error,
                        wayland_client::backend::WaylandError::Io(error) if error.kind() == std::io::ErrorKind::WouldBlock))
                });
                if closed || failed || queue.dispatch_pending(&mut state.borrow_mut()).is_err() || display.flush().is_err() {
                    let mut state = state.borrow_mut();
                    state.cancel_pending_suspend();
                    state.seat = None;
                    if let Some(flag) = flag.upgrade() { flag.take(); }
                    return glib::ControlFlow::Break;
                }
                glib::ControlFlow::Continue
            },
        )));
        Ok(Self { state, watch })
    }
}
impl Drop for Idle {
    fn drop(&mut self) {
        self.state.borrow_mut().cancel_pending_suspend();
        if let Some(source) = self.watch.take() {
            source.remove();
        }
    }
}
