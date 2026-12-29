use super::{button, clipboard::Clipboard, popup_body, popup_heading};
use crate::panel::i18n::{message as tr_format, text as tr};
use crate::panel::{config::Config, keyboard_popover_toggle, popover, suppress_tooltip, tray};
use gtk::{gdk, gio, glib, prelude::*};
use std::{
    cell::{Cell, OnceCell, RefCell},
    ffi::OsStr,
    fs::{self, OpenOptions},
    io,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

const TITLE: &str = "screenshots";

struct CaptureMenu {
    control: glib::WeakRef<gtk::Button>,
    popup: glib::WeakRef<gtk::Popover>,
    full: gtk::Button,
    area: gtk::Button,
    folder: gtk::Button,
    copy: gtk::CheckButton,
    clipboard: Rc<OnceCell<Clipboard>>,
    status: gtk::Label,
    busy: Cell<bool>,
    message: RefCell<String>,
}

pub fn start(
    win: &gtk::Window,
    height: i32,
    config: Rc<Config>,
    clipboard: Rc<OnceCell<Clipboard>>,
) -> gtk::Button {
    let (control, _) = button(height, "screenshot", "camera-photo-symbolic", tr(TITLE));
    control.update_property(&[gtk::accessible::Property::Label(tr(TITLE))]);
    let popup = popover(&control);
    popup.set_widget_name("labwc-screenshot");
    suppress_tooltip(&control, &popup);
    let body = popup_body(&popup);
    body.append(&popup_heading(tr(TITLE)));
    let full = action(&body, tr("entire-screen"));
    let area = action(&body, tr("select-an-area"));
    let copy = gtk::CheckButton::with_label(tr("copy-to-clipboard"));
    copy.set_active(config.screenshot_clipboard());
    body.append(&copy);
    let folder = action(&body, tr("open-folder"));
    let status = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .max_width_chars(34)
        .build();
    body.append(&status);

    let menu = Rc::new(CaptureMenu {
        control: control.downgrade(),
        popup: popup.downgrade(),
        full: full.clone(),
        area: area.clone(),
        folder: folder.clone(),
        copy: copy.clone(),
        clipboard,
        status,
        busy: Cell::new(false),
        message: RefCell::new(String::new()),
    });
    let state = menu.clone();
    let config_on_show = config.clone();
    popup.connect_show(move |_| {
        state.copy.set_active(config_on_show.screenshot_clipboard());
        state.update();
    });
    let weak = Rc::downgrade(&menu);
    copy.connect_toggled(move |check| {
        let active = check.is_active();
        if active != config.screenshot_clipboard()
            && let Err(error) = config.update(|candidate| {
                candidate
                    .keys
                    .set_boolean("screenshot", "copy-to-clipboard", active);
            })
        {
            check.set_active(!active);
            if let Some(menu) = weak.upgrade() {
                menu.report(
                    tr_format("could-not-save-setting", &[("error", error.to_string())]),
                    "error",
                );
            }
        }
    });
    for (action, select_area) in [(full, false), (area, true)] {
        let weak = Rc::downgrade(&menu);
        action.connect_clicked(move |_| {
            if let Some(menu) = weak.upgrade() {
                menu.capture(select_area);
            }
        });
    }
    let weak = Rc::downgrade(&menu);
    folder.connect_clicked(move |_| {
        if let Some(menu) = weak.upgrade() {
            match open_folder() {
                Ok(()) => menu.dismiss(),
                Err(error) => menu.report(error, "error"),
            }
        }
    });
    let toggle = keyboard_popover_toggle(win, &popup);
    control.connect_clicked(move |_| toggle());
    control
}

fn action(body: &gtk::Box, caption: &str) -> gtk::Button {
    let button = gtk::Button::with_label(caption);
    button.add_css_class("flat");
    body.append(&button);
    button
}

impl CaptureMenu {
    fn update(&self) {
        let grim = glib::find_program_in_path("grim").is_some();
        let slurp = glib::find_program_in_path("slurp").is_some();
        let idle = !self.busy.get();
        self.full.set_sensitive(grim && idle);
        self.area.set_sensitive(grim && slurp && idle);
        self.folder.set_sensitive(idle);
        self.copy.set_sensitive(idle);
        let status = self.message.borrow();
        let text = if !grim {
            tr("install-grim-to-take-screenshots").into()
        } else if !slurp && idle {
            [status.as_str(), tr("install-slurp-to-select-an-area")]
                .into_iter()
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            status.clone()
        };
        self.status.set_text(&text);
        self.status.set_visible(!text.is_empty());
    }

    fn report(&self, message: String, summary: &'static str) {
        if let Some(control) = self.control.upgrade() {
            crate::panel::set_tray_summary(&control, tr(summary));
            if message.is_empty() {
                control.set_tooltip_text(Some(tr(TITLE)));
            } else {
                control.set_tooltip_text(Some(&format!("{} · {message}", tr(TITLE))));
            }
        }
        self.message.replace(message);
        self.update();
    }

    fn dismiss(&self) {
        if let Some(popup) = self.popup.upgrade() {
            popup.popdown();
            if let Some(tray) = tray::enclosing_popup(&popup) {
                tray.popdown();
            }
        }
    }

    fn capture(self: &Rc<Self>, area: bool) {
        if self.busy.replace(true) {
            return;
        }
        let copy = self.copy.is_active();
        self.report(tr("taking-screenshot").into(), "capturing");
        self.dismiss();
        let menu = self.clone();
        glib::spawn_future_local(async move {
            // Give labwc a frame to dismiss the GTK popover and any tray above it.
            glib::timeout_future(Duration::from_millis(180)).await;
            let (message, summary) = match capture(area).await {
                Ok(Some(path)) => saved_message(&path, copy, &menu.clipboard).await,
                Ok(None) => (tr("area-selection-canceled").into(), "canceled"),
                Err(error) => (error, "error"),
            };
            menu.busy.set(false);
            menu.report(message, summary);
        });
    }
}

#[derive(Clone)]
pub(in crate::panel) struct WindowScreenshots {
    config: Rc<Config>,
    clipboard: Rc<OnceCell<Clipboard>>,
}

impl WindowScreenshots {
    pub(in crate::panel) fn new(config: Rc<Config>, clipboard: Rc<OnceCell<Clipboard>>) -> Self {
        Self { config, clipboard }
    }

    pub(in crate::panel) async fn save(&self, texture: &gdk::MemoryTexture) -> String {
        let path = match screenshot_path() {
            Ok(path) => path,
            Err(error) => return error,
        };
        if let Err(error) = texture.save_to_png(&path) {
            let _ = fs::remove_file(&path);
            return tr_format("could-not-create-file", &[("e", error.to_string())]);
        }
        saved_message(&path, self.config.screenshot_clipboard(), &self.clipboard).await.0
    }
}

async fn saved_message(path: &Path, copy: bool, clipboard: &OnceCell<Clipboard>) -> (String, &'static str) {
    let saved = tr_format(
        "saved",
        &[("a1", path.file_name().unwrap_or_default().to_string_lossy().into_owned())],
    );
    if !copy {
        return (saved, "done");
    }
    let clipboard = clipboard.get_or_init(|| Clipboard::connect(false));
    match clipboard.copy_png(path).await {
        Ok(()) => (
            tr_format("screenshot-copied-to-clipboard-n", &[("saved", saved)]),
            "in-clipboard",
        ),
        Err(error) => (
            tr_format("ncould-not-copy-to-clipboard", &[("saved", saved), ("error", error.to_string())]),
            "done",
        ),
    }
}

fn screenshot_directory() -> PathBuf {
    let home = glib::home_dir();
    glib::user_special_dir(glib::UserDirectory::Pictures)
        .filter(|path| path != &home)
        .unwrap_or_else(|| home.join("Pictures"))
        .join("Screenshots")
}

fn open_folder() -> Result<(), String> {
    let dir = screenshot_directory();
    fs::create_dir_all(&dir)
        .map_err(|e| tr_format("could-not-create-folder", &[("e", format!("{}", e))]))?;
    gio::AppInfo::launch_default_for_uri(
        &gio::File::for_path(dir).uri(),
        gio::AppLaunchContext::NONE,
    )
    .map_err(|e| tr_format("could-not-open-folder", &[("e", format!("{}", e))]))
}

async fn capture(area: bool) -> Result<Option<PathBuf>, String> {
    let geometry = if area {
        let (child, selection, error) = run(&["slurp".as_ref()], true).await?;
        if !child.is_successful() {
            // slurp exits with status 1 and no diagnostic on cancellation.
            return if child.has_exited() && child.exit_status() == 1 && error.is_empty() {
                Ok(None)
            } else {
                Err(command_error("slurp", &error))
            };
        }
        if selection.is_empty() {
            return Ok(None);
        }
        Some(selection)
    } else {
        None
    };

    let path = screenshot_path()?;
    let mut args: Vec<&OsStr> = vec!["grim".as_ref()];
    if let Some(geometry) = geometry.as_deref() {
        args.extend([OsStr::new("-g"), OsStr::new(geometry)]);
    }
    args.push(path.as_os_str());
    let result = match run(&args, false).await {
        Ok((child, _, _)) if child.is_successful() => Ok(Some(path.clone())),
        Ok((_, _, stderr)) => Err(command_error("grim", &stderr)),
        Err(error) => Err(error),
    };
    if result.is_err() {
        let _ = fs::remove_file(&path);
    }
    result
}

fn screenshot_path() -> Result<PathBuf, String> {
    let dir = screenshot_directory();
    fs::create_dir_all(&dir)
        .map_err(|e| tr_format("could-not-create-folder", &[("e", e.to_string())]))?;
    let stamp = glib::DateTime::now_local()
        .and_then(|date| date.format("%Y-%m-%d_%H-%M-%S"))
        .map_err(|e| e.to_string())?;
    reserve_name(&dir, stamp.as_str())
        .map_err(|e| tr_format("could-not-create-file", &[("e", e.to_string())]))
}

async fn run(args: &[&OsStr], stdout: bool) -> Result<(gio::Subprocess, String, String), String> {
    let mut flags = gio::SubprocessFlags::STDERR_PIPE;
    if stdout {
        flags |= gio::SubprocessFlags::STDOUT_PIPE;
    }
    let command = args[0].to_string_lossy();
    let child = gio::Subprocess::newv(args, flags).map_err(|e| {
        tr_format(
            "could-not-run",
            &[("command", format!("{}", command)), ("e", format!("{}", e))],
        )
    })?;
    let (out, err) = child.communicate_utf8_future(None).await.map_err(|e| {
        tr_format(
            "could-not-get-output-from",
            &[("command", format!("{}", command)), ("e", format!("{}", e))],
        )
    })?;
    let trim =
        |value: Option<glib::GString>| value.map_or_else(String::new, |s| s.trim().to_owned());
    Ok((child, trim(out), trim(err)))
}

fn command_error(command: &str, detail: &str) -> String {
    if detail.is_empty() {
        tr_format(
            "did-not-finish-the-screenshot",
            &[("command", format!("{}", command))],
        )
    } else {
        format!("{command}: {}", detail.lines().next().unwrap_or_default())
    }
}

fn reserve_name(dir: &Path, stamp: &str) -> io::Result<PathBuf> {
    for number in 0..=999 {
        let name = if number == 0 {
            format!("Screenshot_{stamp}.png")
        } else {
            format!("Screenshot_{stamp}_{number}.png")
        };
        let path = dir.join(name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(_) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        tr("no-available-filename"),
    ))
}
