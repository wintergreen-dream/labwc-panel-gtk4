use crate::panel::i18n::{message as tr_format, text as tr};
mod idle;
mod sleep;

pub(super) use sleep::request_suspend;

use super::config::Config;
use gtk::{gio, glib, prelude::*};
use std::cell::{Cell, RefCell};

const GROUP: &str = "desktop";
#[derive(Clone, Copy, PartialEq)]
struct IdleOptions {
    enabled: bool,
    lock: u32,
    suspend: u32,
    before_sleep: bool,
}

impl IdleOptions {
    fn read(config: &Config) -> Self {
        let minutes = |key, default| {
            config
                .keys
                .integer(GROUP, key)
                .unwrap_or(default)
                .clamp(0, 360) as u32
        };
        let idle_enabled = enabled(config, "manage-idle", false);
        Self {
            enabled: idle_enabled,
            lock: minutes("lock-minutes", 5),
            suspend: minutes("suspend-minutes", 0),
            before_sleep: enabled(
                config,
                "lock-before-system-sleep",
                idle_enabled && enabled(config, "lock-before-sleep", true),
            ),
        }
    }
}

fn enabled(config: &Config, key: &str, default: bool) -> bool {
    config.keys.boolean(GROUP, key).unwrap_or(default)
}

type LockCallback = Box<dyn FnOnce(bool)>;

thread_local! {
    static LOCK_CALLBACKS: RefCell<Vec<LockCallback>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn request_lock() -> Result<(), Box<dyn std::error::Error>> {
    start_lock(Box::new(|locked| {
        if !locked {
            eprintln!("{}", tr("gtklock-did-not-confirm-screen-locking"));
        }
    }))
}

fn start_lock(callback: LockCallback) -> Result<(), Box<dyn std::error::Error>> {
    LOCK_CALLBACKS.with(|callbacks| {
        if !callbacks.borrow().is_empty() {
            callbacks.borrow_mut().push(callback);
            return Ok(());
        }
        let executable = glib::find_program_in_path("gtklock")
            .ok_or(tr("gtklock-not-found-install-the-gtklock-package"))?;
        let process = gio::Subprocess::newv(
            &[executable.as_os_str(), "--daemonize".as_ref()],
            gio::SubprocessFlags::NONE,
        )?;
        callbacks.borrow_mut().push(callback);
        glib::spawn_future_local(async move {
            // The daemonizing parent exits successfully after the compositor locks.
            let ready = process.wait_check_future().await.is_ok();
            let callbacks = LOCK_CALLBACKS.with(|callbacks| callbacks.take());
            for callback in callbacks {
                callback(ready);
            }
        });
        Ok(())
    })
}

pub struct Desktop {
    inactivity: RefCell<Option<idle::Idle>>,
    sleep: RefCell<Option<sleep::Sleep>>,
    idle_options: Cell<Option<IdleOptions>>,
}

impl Desktop {
    pub fn new() -> Self {
        Self {
            inactivity: RefCell::new(None),
            sleep: RefCell::new(None),
            idle_options: Cell::new(None),
        }
    }

    pub fn apply(&self, config: &Config) {
        let options = IdleOptions::read(config);
        let previous = self.idle_options.replace(Some(options));
        if previous == Some(options) {
            return;
        }
        let lock_delay = |options: IdleOptions| if options.enabled { options.lock } else { 0 };
        if previous.map(|options| options.before_sleep) != Some(options.before_sleep) {
            self.sleep.replace(None);
            match sleep::Sleep::start(options.before_sleep) {
                Ok(sleep) => {
                    self.sleep.replace(Some(sleep));
                }
                Err(error) => eprintln!(
                    "{}",
                    tr_format("logind-integration", &[("error", format!("{}", error))])
                ),
            }
        }
        let timers = |options: IdleOptions| (lock_delay(options), options.suspend);
        let (lock, suspend) = timers(options);
        if previous.map(timers) != Some((lock, suspend)) {
            self.inactivity.replace(None);
            if lock != 0 || suspend != 0 {
                match idle::Idle::start(lock, suspend) {
                    Ok(idle) => {
                        self.inactivity.replace(Some(idle));
                    }
                    Err(error) => eprintln!(
                        "{}",
                        tr_format("idle-timers", &[("error", format!("{}", error))])
                    ),
                }
            }
        }
    }
}

pub struct Settings {
    idle: gtk::CheckButton,
    lock: gtk::SpinButton,
    suspend: gtk::SpinButton,
    sleep: gtk::CheckButton,
}

impl Settings {
    pub fn new(config: &Config) -> (gtk::Box, Self) {
        let idle = IdleOptions::read(config);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 10);
        let locker = if glib::find_program_in_path("gtklock").is_some() {
            tr("screen-locker-gtklock")
        } else {
            tr("install-the-gtklock-package-to-lock-the-screen")
        };
        let locker = gtk::Label::new(Some(locker));
        locker.set_xalign(0.0);
        locker.set_wrap(true);
        body.append(&locker);
        let manage_idle = gtk::CheckButton::with_label(tr("lock-the-session-when-idle"));
        manage_idle.set_active(idle.enabled);
        body.append(&manage_idle);
        let time = |title, value| {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let spin = gtk::SpinButton::with_range(0.0, 360.0, 1.0);
            spin.set_value(f64::from(value));
            spin.set_tooltip_text(Some(tr("label-0-disables-the-timer")));
            row.append(&gtk::Label::new(Some(title)));
            row.append(&spin);
            body.append(&row);
            spin
        };
        let lock = time(tr("lock-after-min"), idle.lock);
        let suspend = time(tr("suspend-when-idle-min"), idle.suspend);
        let sleep = gtk::CheckButton::with_label(tr("lock-before-sleep"));
        sleep.set_active(idle.before_sleep);
        body.append(&sleep);
        let sleep_info = gtk::Label::new(Some(tr("the-system-handles-sleep-and-wake")));
        sleep_info.set_xalign(0.0);
        sleep_info.set_wrap(true);
        body.append(&sleep_info);
        (
            body,
            Self {
                idle: manage_idle,
                lock,
                suspend,
                sleep,
            },
        )
    }

    pub fn save(&self, config: &Config) {
        let keys = &config.keys;
        keys.set_boolean(GROUP, "manage-idle", self.idle.is_active());
        self.lock.update();
        self.suspend.update();
        keys.set_integer(GROUP, "lock-minutes", self.lock.value_as_int());
        keys.set_integer(GROUP, "suspend-minutes", self.suspend.value_as_int());
        keys.set_boolean(GROUP, "lock-before-system-sleep", self.sleep.is_active());
    }
}
