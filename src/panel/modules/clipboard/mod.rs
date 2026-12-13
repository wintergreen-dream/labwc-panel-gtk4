use crate::panel::i18n::{message as tr_format, text as tr};
mod wayland;

use super::{button, popup_body, popup_heading};
use crate::panel::{keyboard_popover_toggle, popover, suppress_tooltip};
use futures_util::future::{Either, select};
use gtk::{gio, glib, prelude::*};
use std::{
    cell::RefCell,
    os::fd::OwnedFd,
    path::Path,
    rc::{Rc, Weak},
    time::Duration,
};

const TITLE: &str = "clipboard";
const MAX_BYTES: usize = 16 * 1024 * 1024;
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(3);
const FORMATS: &[&[&str]] = &[
    &[
        "text/plain;charset=utf-8",
        "UTF8_STRING",
        "text/plain",
        "STRING",
    ],
    &[
        "image/png",
        "image/jpeg",
        "image/webp",
        "image/bmp",
        "image/gif",
        "image/tiff",
    ],
    &["text/html"],
    &["text/rtf", "application/rtf"],
];
const SKIP: &[&str] = &[
    "x-kde-passwordManagerHint",
    "application/x-kde-passwordManagerHint",
    "application/x-keepassxc-browser",
    "x-special/gnome-copied-files",
    "application/x-kde-cutselection",
];

type Payload = Vec<(String, glib::Bytes)>;

fn skip_mime(mime: &str) -> bool {
    SKIP.iter().any(|name| mime.eq_ignore_ascii_case(name))
}

pub struct Clipboard {
    state: Option<Rc<RefCell<State>>>,
    watch: Option<glib::SourceId>,
}

impl Clipboard {
    pub fn connect(monitoring: bool) -> Self {
        wayland::connect(monitoring)
    }

    pub fn stop_monitoring(&self) {
        if let Some(state) = &self.state {
            let mut state = state.borrow_mut();
            if state.monitoring {
                state.monitoring = false;
                state.controls = Controls::default();
                state.reset();
            }
        }
    }

    pub async fn copy_png(&self, path: &Path) -> Result<(), String> {
        let state = self
            .state
            .as_ref()
            .ok_or(tr("wayland-clipboard-unavailable"))?;
        let input = gio::File::for_path(path)
            .read_future(glib::Priority::DEFAULT)
            .await
            .map_err(|error| {
                tr_format(
                    "could-not-read-screenshot",
                    &[("error", format!("{}", error))],
                )
            })?;
        let bytes = read_data(&input, MAX_BYTES).await?;
        if bytes.is_empty() {
            return Err(tr("screenshot-file-is-empty").into());
        }
        state
            .borrow_mut()
            .publish(vec![("image/png".into(), glib::Bytes::from_owned(bytes))])
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        if let Some(id) = self.watch.take()
            && let Some(source) = glib::MainContext::default().find_source_by_id(&id)
        {
            source.destroy();
        }
        if let Some(state) = &self.state {
            state.borrow_mut().reset();
        }
    }
}

#[derive(Default)]
struct Controls {
    anchor: glib::WeakRef<gtk::Button>,
    status: glib::WeakRef<gtk::Label>,
    enabled: glib::WeakRef<gtk::CheckButton>,
    clear: glib::WeakRef<gtk::Button>,
}

impl Controls {
    fn update(&self, message: &str, summary: &str, available: bool) {
        if let Some(anchor) = self.anchor.upgrade() {
            crate::panel::set_tray_summary(&anchor, summary);
            anchor.set_tooltip_text(Some(&format!("{} · {message}", tr(TITLE))));
        }
        if let Some(status) = self.status.upgrade() {
            status.set_text(message);
        }
        if let Some(enabled) = self.enabled.upgrade() {
            enabled.set_sensitive(available);
        }
        if let Some(clear) = self.clear.upgrade() {
            clear.set_sensitive(available);
        }
    }
}

pub fn button_for(win: &gtk::Window, height: i32, clipboard: &Clipboard) -> gtk::Button {
    let (anchor, _) = button(height, "clipboard", "edit-paste-symbolic", tr(TITLE));
    anchor.update_property(&[gtk::accessible::Property::Label(tr(TITLE))]);
    let popup = popover(&anchor);
    popup.set_widget_name("labwc-clipboard");
    suppress_tooltip(&anchor, &popup);
    let body = popup_body(&popup);
    body.append(&popup_heading(tr(TITLE)));
    let enabled = gtk::CheckButton::with_label(tr("keep-copied-data"));
    enabled.set_active(true);
    body.append(&enabled);
    let status = gtk::Label::new(None);
    status.set_xalign(0.0);
    status.set_wrap(true);
    status.set_max_width_chars(32);
    body.append(&status);
    let clear = gtk::Button::with_label(tr("clear-clipboard"));
    clear.add_css_class("flat");
    body.append(&clear);
    let controls = Controls {
        anchor: anchor.downgrade(),
        status: status.downgrade(),
        enabled: enabled.downgrade(),
        clear: clear.downgrade(),
    };
    if let Some(state) = &clipboard.state {
        {
            let mut state = state.borrow_mut();
            state.monitoring = true;
            enabled.set_active(state.enabled);
            state.controls = controls;
            state.refresh();
        }
        let weak = Rc::downgrade(state);
        enabled.connect_toggled(move |button| {
            if let Some(state) = weak.upgrade() {
                state.borrow_mut().set_enabled(button.is_active());
            }
        });
        let weak = Rc::downgrade(state);
        clear.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                state.borrow_mut().clear();
            }
        });
    } else {
        controls.update(
            tr("unavailable-in-this-wayland-session"),
            tr("unavailable-2"),
            false,
        );
    }
    let toggle = keyboard_popover_toggle(win, &popup);
    anchor.connect_clicked(move |_| toggle());
    anchor
}

struct State {
    connection: wayland_client::Connection,
    queue: wayland_client::QueueHandle<Self>,
    backend: Option<wayland::Backend>,
    controls: Controls,
    own_mime: String,
    weak: Weak<RefCell<Self>>,
    reading: Option<glib::JoinHandle<()>>,
    saved: Payload,
    enabled: bool,
    monitoring: bool,
    missing: bool,
    owned: bool,
}

impl State {
    fn reset(&mut self) {
        if let Some(reading) = self.reading.take() {
            reading.abort();
        }
        self.saved.clear();
    }

    fn refresh(&self) {
        let available = self.backend.is_some();
        let (status, summary) = if !available {
            ("unavailable-in-this-wayland-session", "unavailable-2")
        } else if !self.enabled {
            ("clipboard-retention-paused", "paused")
        } else if self.owned {
            ("panel-is-retaining-clipboard-contents", "saved-3")
        } else if !self.saved.is_empty() {
            ("most-recent-copy-retained", "saved-3")
        } else {
            ("waiting-for-clipboard-data", "ready")
        };
        self.controls.update(tr(status), tr(summary), available);
    }

    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.reset();
        }
        self.refresh();
    }

    fn clear(&mut self) {
        self.reset();
        self.owned = false;
        if let Some(backend) = &self.backend {
            backend.clear();
            let _ = self.connection.flush();
        }
        self.refresh();
    }

    fn selected(&mut self, offered: &[String], mut receive: impl FnMut(String, &OwnedFd)) {
        self.missing = false;
        self.reset();
        self.owned = offered.contains(&self.own_mime);
        if !self.owned
            && self.enabled
            && self.monitoring
            && !offered.iter().any(|mime| skip_mime(mime))
        {
            let pipes: Vec<_> = FORMATS
                .iter()
                .filter_map(|preferred| {
                    let mime = preferred.iter().find_map(|name| {
                        offered.iter().find(|item| item.eq_ignore_ascii_case(name))
                    })?;
                    let (reader, writer) =
                        rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC).ok()?;
                    receive(mime.clone(), &writer);
                    Some((mime.clone(), reader))
                })
                .collect();
            if !pipes.is_empty() {
                let weak = self.weak.clone();
                self.reading = Some(glib::spawn_future_local(async move {
                    let saved = read_offer(pipes).await;
                    if let Some(state) = weak.upgrade() {
                        let mut state = state.borrow_mut();
                        state.reading.take();
                        state.saved = saved;
                        state.restore_selection();
                        state.refresh();
                    }
                }));
            }
        }
        self.refresh();
    }

    fn lost(&mut self) {
        self.missing = true;
        self.owned = false;
        let weak = self.weak.clone();
        glib::idle_add_local_once(move || {
            if let Some(state) = weak.upgrade() {
                let mut state = state.borrow_mut();
                state.restore_selection();
                state.refresh();
            }
        });
    }

    fn restore_selection(&mut self) {
        if self.enabled && self.monitoring && self.missing && !self.saved.is_empty() {
            let data = std::mem::take(&mut self.saved);
            let _ = self.publish(data);
        }
    }

    fn publish(&mut self, data: Payload) -> Result<(), String> {
        self.reset();
        let backend = self
            .backend
            .as_ref()
            .ok_or(tr("wayland-clipboard-unavailable"))?;
        backend.publish(&self.queue, &self.own_mime, data);
        self.connection.flush().map_err(|error| error.to_string())?;
        self.missing = false;
        self.owned = true;
        self.refresh();
        Ok(())
    }

    fn disconnected(&mut self) {
        self.reset();
        self.backend = None;
        self.owned = false;
        self.refresh();
    }
}

async fn read_offer(pipes: Vec<(String, OwnedFd)>) -> Payload {
    let mut saved = Vec::new();
    let mut remaining = MAX_BYTES;
    for (mime, reader) in pipes {
        if remaining == 0 {
            break;
        }
        let input = gio::UnixInputStream::take_fd(reader);
        let read = Box::pin(read_data(&input, remaining));
        if let Either::Left((Ok(data), _)) =
            select(read, Box::pin(glib::timeout_future(TRANSFER_TIMEOUT))).await
            && !data.is_empty()
        {
            remaining -= data.len();
            let utf8 = mime.eq_ignore_ascii_case("UTF8_STRING")
                || mime.eq_ignore_ascii_case("text/plain;charset=utf-8")
                || mime.eq_ignore_ascii_case("text/plain");
            let bytes = glib::Bytes::from_owned(data);
            if utf8 && std::str::from_utf8(bytes.as_ref()).is_ok() {
                for alias in ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"] {
                    saved.push((alias.into(), bytes.clone()));
                }
            } else {
                saved.push((mime, bytes));
            }
        }
    }
    saved
}

async fn read_data(input: &impl IsA<gio::InputStream>, limit: usize) -> Result<Vec<u8>, String> {
    let mut data = Vec::new();
    loop {
        let chunk = input
            .read_bytes_future(
                (limit + 1 - data.len()).min(64 * 1024),
                glib::Priority::DEFAULT,
            )
            .await
            .map_err(|error| error.to_string())?;
        if chunk.is_empty() {
            return Ok(data);
        }
        if data.len() + chunk.len() > limit {
            return Err(tr_format(
                "screenshot-exceeds-the-mib-clipboard-limit",
                &[("a1", format!("{}", limit / (1024 * 1024)))],
            ));
        }
        data.extend_from_slice(chunk.as_ref());
    }
}

fn send(fd: OwnedFd, bytes: glib::Bytes) {
    glib::spawn_future_local(async move {
        let stream = gio::UnixOutputStream::take_fd(fd);
        let _ = select(
            stream.write_all_future(bytes, glib::Priority::DEFAULT),
            Box::pin(glib::timeout_future(TRANSFER_TIMEOUT)),
        )
        .await;
    });
}
