use super::{config::Config, settings, theme};
use crate::panel::i18n::message as tr_format;
use gtk::{gio, glib, prelude::*};
use std::{cell::RefCell, error::Error, io::Write, path::PathBuf, rc::Rc};

pub fn start(config: &Config) -> Result<gio::Subprocess, Box<dyn Error>> {
    let mut args = vec![
        "/proc/self/exe".into(),
        "--settings-window".into(),
        "--config".into(),
        config.options.path.clone().into_os_string(),
    ];
    for (flag, value) in [
        ("--height", config.options.height),
        ("--task-width", config.options.task_width),
    ] {
        if let Some(value) = value {
            args.extend([flag.into(), value.to_string().into()]);
        }
    }
    let args = args.iter().map(|arg| arg.as_os_str()).collect::<Vec<_>>();
    Ok(gio::Subprocess::newv(
        &args,
        gio::SubprocessFlags::STDIN_PIPE | gio::SubprocessFlags::STDOUT_PIPE,
    )?)
}

pub fn send(process: &gio::Subprocess, message: &[u8]) -> bool {
    process.stdin_pipe().is_some_and(|stream| {
        stream
            .write_all(message, gio::Cancellable::NONE)
            .is_ok_and(|(written, error)| written == message.len() && error.is_none())
    })
}

fn notify_parent() {
    let _ = writeln!(std::io::stdout(), "applied");
}

struct Session {
    config: Rc<Config>,
    window: RefCell<Option<settings::Window>>,
    loop_: glib::MainLoop,
}

impl Session {
    fn open(self: &Rc<Self>, backup: Option<PathBuf>) {
        let session = Rc::downgrade(self);
        let window = settings::open(self.config.clone(), backup, notify_parent, move |backup| {
            if let Some(session) = session.upgrade() {
                notify_parent();
                session.open(Some(backup));
            }
        });
        if let Some(widget) = window.widget.upgrade() {
            let loop_ = self.loop_.clone();
            widget.connect_close_request(move |_| {
                loop_.quit();
                glib::Propagation::Proceed
            });
        }
        self.window.replace(Some(window));
    }

    fn sync(&self) {
        let previous = self.config.launchers();
        let old_tray = self.config.tray_items();
        if let Err(error) = self.config.reload() {
            eprintln!(
                "{}",
                tr_format(
                    "could-not-reload-settings",
                    &[("error", format!("{}", error))]
                )
            );
            return;
        }
        if let Some(window) = self.window.borrow().as_ref() {
            window.sync_launcher_order(&previous, &self.config.launchers());
            let new_tray = self.config.tray_items();
            for id in old_tray.iter().chain(&new_tray) {
                if old_tray.contains(id) != new_tray.contains(id) {
                    window.update_placement(id, !new_tray.contains(id));
                }
            }
        }
    }
}

pub fn run(config: Rc<Config>) -> Result<(), Box<dyn Error>> {
    theme::read_settings_theme(&config);
    let session = Rc::new(Session {
        config,
        window: RefCell::new(None),
        loop_: glib::MainLoop::new(None, false),
    });
    session.open(None);
    let fd = rustix::io::dup(std::io::stdin())?;
    let input = gio::DataInputStream::new(&gio::UnixInputStream::take_fd(fd));
    let weak = Rc::downgrade(&session);
    glib::spawn_future_local(async move {
        while let Ok(Some(message)) = input.read_line_utf8_future(glib::Priority::DEFAULT).await {
            let Some(session) = weak.upgrade() else {
                return;
            };
            match message.as_str() {
                "show" => {
                    if let Some(window) = session
                        .window
                        .borrow()
                        .as_ref()
                        .and_then(|window| window.widget.upgrade())
                    {
                        window.present();
                    }
                }
                "sync" => session.sync(),
                _ => {}
            }
        }
        if let Some(session) = weak.upgrade() {
            session.loop_.quit();
        }
    });
    session.loop_.run();
    Ok(())
}
