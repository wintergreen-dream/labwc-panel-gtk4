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
    Connection, Dispatch, Proxy, QueueHandle, WEnum, delegate_noop,
    protocol::{
        wl_output::WlOutput,
        wl_registry::{self, WlRegistry},
        wl_seat::WlSeat,
    },
};
use wayland_protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1::{self, ExtIdleNotificationV1},
    ext_idle_notifier_v1::ExtIdleNotifierV1,
};

use wayland_protocols_wlr::output_power_management::v1::client::{
    zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1,
    zwlr_output_power_v1::{self as power, ZwlrOutputPowerV1},
};

const IDLE_PROBE: Duration = Duration::from_secs(1);

enum Timer {
    Activity,
    Lock,
    Suspend,
    DisplayOff,
}

struct DisplayPower {
    output: WlOutput,
    control: ZwlrOutputPowerV1,
    mode: Option<power::Mode>,
    turned_off: bool,
}

impl DisplayPower {
    fn destroy(self) {
        self.control.destroy();
        if self.output.version() >= 3 {
            self.output.release();
        }
    }
}

struct State {
    lock: u32,
    suspend: u32,
    display_off: u32,
    power_manager: Option<ZwlrOutputPowerManagerV1>,
    displays: HashMap<u32, DisplayPower>,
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

    fn blank_displays(&mut self) {
        for display in self.displays.values_mut() {
            if display.mode == Some(power::Mode::On) {
                display.control.set_mode(power::Mode::Off);
                display.turned_off = true;
            }
        }
    }

    fn wake_displays(&mut self) {
        for display in self.displays.values_mut() {
            if display.turned_off {
                display.control.set_mode(power::Mode::On);
                display.turned_off = false;
            }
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
        if interface == "wl_output"
            && let Some(manager) = &self.power_manager
        {
            self.displays.entry(name).or_insert_with(|| {
                let output = registry.bind(name, version.min(3), queue, ());
                let control = manager.get_output_power(&output, queue, name);
                DisplayPower { output, control, mode: None, turned_off: false }
            });
        }
        if interface == "wl_seat" && self.seat.is_none() {
            let Some(notifier) = &self.notifier else {
                return;
            };
            let seat: WlSeat = registry.bind(name, version.min(7), queue, ());
            for (minutes, action) in [
                (self.lock, Timer::Lock),
                (self.suspend, Timer::Suspend),
                (self.display_off, Timer::DisplayOff),
            ] {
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
                if interface == "zwlr_output_power_manager_v1" && state.display_off != 0 {
                    state.power_manager = Some(registry.bind(name, 1, queue, ()));
                    for (output, (kind, version)) in state.registry.clone() {
                        if kind == "wl_output" {
                            state.bind_global(registry, output, &kind, version, queue);
                        }
                    }
                }
                state.bind_global(registry, name, &interface, version, queue);
                state.registry.insert(name, (interface, version));
            }
            wl_registry::Event::GlobalRemove { name } => {
                state.registry.remove(&name);
                if let Some(display) = state.displays.remove(&name) {
                    display.destroy();
                }
                if state
                    .seat
                    .as_ref()
                    .is_some_and(|(seat_name, _)| *seat_name == name)
                {
                    state.cancel_pending_suspend();
                    state.wake_displays();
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
            (Timer::DisplayOff, Idled) => state.blank_displays(),
            (Timer::DisplayOff, Resumed) => state.wake_displays(),
            _ => {}
        }
    }
}

impl Dispatch<ZwlrOutputPowerV1, u32> for State {
    fn event(
        state: &mut Self,
        control: &ZwlrOutputPowerV1,
        event: power::Event,
        name: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(display) = state.displays.get_mut(name) else {
            return;
        };
        if &display.control != control {
            return;
        }
        match event {
            power::Event::Mode { mode: WEnum::Value(mode) } => display.mode = Some(mode),
            power::Event::Failed => {
                if let Some(display) = state.displays.remove(name) {
                    display.destroy();
                }
            }
            _ => {}
        }
    }
}

delegate_noop!(State: ignore WlOutput);
delegate_noop!(State: ignore ZwlrOutputPowerManagerV1);
delegate_noop!(State: ignore WlSeat);
delegate_noop!(State: ignore ExtIdleNotifierV1);

pub(super) struct Idle {
    connection: Connection,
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

    pub(super) fn start(lock: u32, suspend: u32, display_off: u32) -> Result<Self, Box<dyn Error>> {
        let connection = Connection::connect_to_env()?;
        let mut queue = connection.new_event_queue();
        let registry = connection.display().get_registry(&queue.handle(), ());
        let mut state = State {
            lock,
            suspend,
            display_off,
            power_manager: None,
            displays: HashMap::new(),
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
        if display_off != 0 && state.power_manager.is_none() {
            eprintln!("{}", tr("missing-output-power-management"));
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
        Ok(Self { connection, state, watch })
    }
}
impl Drop for Idle {
    fn drop(&mut self) {
        let mut state = self.state.borrow_mut();
        state.cancel_pending_suspend();
        state.wake_displays();
        let _ = self.connection.flush();
        if let Some(source) = self.watch.take() {
            source.remove();
        }
    }
}
