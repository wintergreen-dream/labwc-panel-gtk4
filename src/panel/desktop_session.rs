use crate::panel::i18n::{message as tr_format, text as tr};
mod idle;
mod sleep;

pub(super) use sleep::request_suspend;

use super::config::Config;
use gtk::{gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const GROUP: &str = "desktop";
#[derive(Clone, Copy, PartialEq)]
pub(super) struct IdleOptions {
    enabled: bool,
    lock: u32,
    suspend: u32,
    display_off: u32,
    before_sleep: bool,
}

impl IdleOptions {
    pub(super) fn read(config: &Config) -> Self {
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
            display_off: minutes("display-off-minutes", 0),
            before_sleep: enabled(
                config,
                "lock-before-system-sleep",
                idle_enabled && enabled(config, "lock-before-sleep", true),
            ),
        }
    }

    fn lock_delay(self) -> u32 {
        if self.enabled { self.lock } else { 0 }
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

    pub(super) fn apply(&self, options: IdleOptions) {
        let previous = self.idle_options.replace(Some(options));
        if previous == Some(options) {
            return;
        }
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
        let timers = |options: IdleOptions| {
            (options.lock_delay(), options.suspend, options.display_off)
        };
        let (lock, suspend, display_off) = timers(options);
        if previous.map(timers) != Some((lock, suspend, display_off)) {
            self.inactivity.replace(None);
            if lock != 0 || suspend != 0 || display_off != 0 {
                match idle::Idle::start(lock, suspend, display_off) {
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

pub(super) fn indicator(
    window: &gtk::Window,
    height: i32,
    options: IdleOptions,
    desktop: &Rc<Desktop>,
) -> gtk::Button {
    let delay = |minutes: u32| {
        if minutes == 0 {
            tr("idle-timer-off").into()
        } else {
            tr_format("idle-timer-minutes", &[("a1", minutes.to_string())])
        }
    };
    let rows = [
        (tr("idle-lock-status"), delay(options.lock_delay())),
        (tr("idle-display-off-status"), delay(options.display_off)),
        (tr("idle-suspend-status"), delay(options.suspend)),
        (
            tr("lock-before-sleep"),
            tr(if options.before_sleep { "idle-timer-on" } else { "idle-timer-off" }).into(),
        ),
    ];
    let tooltip = rows
        .iter()
        .map(|(name, state)| format!("{name} · {state}"))
        .collect::<Vec<_>>()
        .join("\n");
    let (button, _) = super::modules::button(
        height,
        "locking-indicator",
        "system-lock-screen-symbolic",
        &tooltip,
    );
    button.update_property(&[gtk::accessible::Property::Label(tr("lock-indicator"))]);
    let popup = super::popover(&button);
    super::suppress_tooltip(&button, &popup);
    let body = super::modules::popup_body(&popup);
    body.append(&super::modules::popup_heading(tr("lock-indicator")));
    let grid = gtk::Grid::builder()
        .row_spacing(4)
        .column_spacing(16)
        .build();
    for (row, (name, state)) in rows.iter().enumerate() {
        let caption = gtk::Label::builder().label(*name).xalign(0.0).build();
        let value = gtk::Label::builder().label(state.as_str()).xalign(1.0).build();
        grid.attach(&caption, 0, row as i32, 1, 1);
        grid.attach(&value, 1, row as i32, 1, 1);
    }
    body.append(&grid);
    let toggle = super::keyboard_popover_toggle(window, &popup);
    button.connect_clicked(move |_| toggle());

    if options.lock_delay() > 0 {
        let weak = button.downgrade();
        let desktop = Rc::downgrade(desktop);
        glib::timeout_add_seconds_local(1, move || {
            let (Some(button), Some(desktop)) = (weak.upgrade(), desktop.upgrade()) else {
                return glib::ControlFlow::Break;
            };
            let summary = desktop
                .inactivity
                .borrow()
                .as_ref()
                .and_then(idle::Idle::remaining_to_lock)
                .and_then(|remaining| chrono::Duration::from_std(remaining).ok())
                .map_or_else(String::new, |remaining| {
                    (chrono::Local::now() + remaining).format("%H:%M").to_string()
                });
            if let Some(control) = button.downcast_ref::<super::PanelButton>()
                && control.tray_summary().as_str() != summary.as_str()
            {
                super::set_tray_summary(&button, &summary);
            }
            glib::ControlFlow::Continue
        });
    }

    button
}

pub struct Settings {
    idle: gtk::CheckButton,
    lock: gtk::SpinButton,
    suspend: gtk::SpinButton,
    display_off: gtk::SpinButton,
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
        let display_off = time(tr("display-off-when-idle-min"), idle.display_off);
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
                display_off,
                sleep,
            },
        )
    }

    pub fn save(&self, config: &Config) {
        let keys = &config.keys;
        keys.set_boolean(GROUP, "manage-idle", self.idle.is_active());
        self.lock.update();
        self.suspend.update();
        self.display_off.update();
        keys.set_integer(GROUP, "lock-minutes", self.lock.value_as_int());
        keys.set_integer(GROUP, "suspend-minutes", self.suspend.value_as_int());
        keys.set_integer(GROUP, "display-off-minutes", self.display_off.value_as_int());
        keys.set_boolean(GROUP, "lock-before-system-sleep", self.sleep.is_active());
    }
}
