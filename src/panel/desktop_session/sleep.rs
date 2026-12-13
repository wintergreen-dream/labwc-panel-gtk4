use super::{request_lock, start_lock};
use crate::panel::i18n::{message as tr_format, text as tr};
use gtk::{
    gio,
    glib::{
        self,
        prelude::*,
        variant::{Handle, ObjectPath},
    },
    prelude::*,
};
use std::{
    cell::{Cell, RefCell},
    error::Error,
    os::fd::OwnedFd,
    rc::Rc,
};

const BUS: &str = "org.freedesktop.login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
const PATH: &str = "/org/freedesktop/login1";

pub(in crate::panel) async fn request_suspend(interactive: bool) -> Result<(), glib::Error> {
    let bus = gio::bus_get_future(gio::BusType::System).await?;
    bus.call_future(
        Some(BUS),
        PATH,
        MANAGER,
        "Suspend",
        Some(&(interactive,).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        -1,
    )
    .await?;
    Ok(())
}

struct State {
    bus: gio::DBusConnection,
    inhibitor: RefCell<Option<OwnedFd>>,
    generation: Cell<u32>,
}

impl State {
    fn inhibit(self: &Rc<Self>) {
        let generation = self.generation.get().wrapping_add(1);
        self.generation.set(generation);
        let bus = self.bus.clone();
        let state = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = bus
                .call_with_unix_fd_list_future(
                    Some(BUS),
                    PATH,
                    MANAGER,
                    "Inhibit",
                    Some(
                        &(
                            "sleep",
                            "Labwc Panel",
                            "Lock the session before sleep",
                            "delay",
                        )
                            .to_variant(),
                    ),
                    None,
                    gio::DBusCallFlags::NONE,
                    3000,
                    gio::UnixFDList::NONE,
                )
                .await;
            let Some(state) = state
                .upgrade()
                .filter(|state| state.generation.get() == generation)
            else {
                return;
            };
            match result {
                Ok((reply, Some(fds))) => {
                    if let Some((Handle(index),)) = reply.get::<(Handle,)>()
                        && let Ok(fd) = fds.get(index)
                    {
                        state.inhibitor.replace(Some(fd));
                    }
                }
                Ok(_) => eprintln!("{}", tr("logind-did-not-return-a-sleep-delay-descriptor")),
                Err(error) => eprintln!(
                    "{}",
                    tr_format(
                        "waiting-for-lock-before-sleep",
                        &[("error", format!("{}", error))]
                    )
                ),
            }
        });
    }
}

pub(super) struct Sleep {
    state: Rc<State>,
    _subscriptions: Vec<gio::SignalSubscription>,
}

impl Sleep {
    pub(super) fn start(before_sleep: bool) -> Result<Self, Box<dyn Error>> {
        let bus = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)?;
        let session = bus
            .call_sync(
                Some(BUS),
                PATH,
                MANAGER,
                "GetSessionByPID",
                Some(&(std::process::id(),).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                1500,
                gio::Cancellable::NONE,
            )?
            .get::<(ObjectPath,)>()
            .ok_or(tr("logind-did-not-return-a-session-path"))?
            .0;
        let state = Rc::new(State {
            bus: bus.clone(),
            inhibitor: RefCell::new(None),
            generation: Cell::new(0),
        });
        let mut subscriptions = vec![bus.subscribe_to_signal(
            Some(BUS),
            Some("org.freedesktop.login1.Session"),
            Some("Lock"),
            Some(session.as_str()),
            None,
            gio::DBusSignalFlags::NONE,
            |_| {
                if let Err(error) = request_lock() {
                    eprintln!(
                        "{}",
                        tr_format("logind-lock-request", &[("error", format!("{}", error))])
                    );
                }
            },
        )];
        if before_sleep {
            let weak = Rc::downgrade(&state);
            subscriptions.push(bus.subscribe_to_signal(
                Some(BUS),
                Some(MANAGER),
                Some("PrepareForSleep"),
                Some(PATH),
                None,
                gio::DBusSignalFlags::NONE,
                move |signal| {
                    let Some(state) = weak.upgrade() else { return };
                    match signal.parameters.get::<(bool,)>() {
                        Some((true,)) => {
                            let generation = state.generation.get();
                            let callback_state = Rc::downgrade(&state);
                            if let Err(error) = start_lock(Box::new(move |locked| {
                                if locked
                                    && let Some(state) = callback_state
                                        .upgrade()
                                        .filter(|state| state.generation.get() == generation)
                                {
                                    state.inhibitor.take();
                                } else if !locked {
                                    eprintln!("{}", tr("lock-before-sleep-was-not-confirmed"));
                                }
                            })) {
                                eprintln!(
                                    "{}",
                                    tr_format(
                                        "could-not-start-locking-before-sleep",
                                        &[("error", format!("{}", error))]
                                    )
                                );
                            }
                        }
                        Some((false,)) => {
                            state.inhibitor.take();
                            state.inhibit();
                        }
                        None => {}
                    }
                },
            ));
            state.inhibit();
        }
        Ok(Self {
            state,
            _subscriptions: subscriptions,
        })
    }
}

impl Drop for Sleep {
    fn drop(&mut self) {
        self.state.inhibitor.take();
    }
}
