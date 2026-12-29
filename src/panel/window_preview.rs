use super::{modules::screenshot::WindowScreenshots, windows::{PreviewActions, Windows}};
use crate::panel::i18n::text as tr;
use gtk::{gdk, glib, prelude::*};
use std::{
    cell::RefCell,
    collections::VecDeque,
    fs::File,
    os::fd::AsFd,
    os::unix::fs::FileExt,
    rc::Rc,
    time::Duration,
};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, WEnum, delegate_noop, event_created_child,
    globals::GlobalList,
    protocol::{wl_buffer, wl_output, wl_shm, wl_shm_pool},
};
use wayland_protocols::ext::{
    foreign_toplevel_list::v1::client::{
        ext_foreign_toplevel_handle_v1 as toplevel, ext_foreign_toplevel_list_v1 as list,
    },
    image_capture_source::v1::client::{
        ext_foreign_toplevel_image_capture_source_manager_v1 as source_manager,
        ext_image_capture_source_v1 as source,
    },
    image_copy_capture::v1::client::{
        ext_image_copy_capture_frame_v1 as frame, ext_image_copy_capture_manager_v1 as copy,
        ext_image_copy_capture_session_v1 as session,
    },
};

const HOVER_DELAY: Duration = Duration::from_millis(400);
const CAPTURE_TIMEOUT: Duration = Duration::from_millis(1500);
const MAX_CAPTURE_BYTES: u64 = 32 * 1024 * 1024;
const PREVIEW_WIDTH: u32 = 288;
const PREVIEW_HEIGHT: u32 = 182;
const LEAVE_DELAY: Duration = Duration::from_millis(350);

fn debug(message: std::fmt::Arguments<'_>) {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *ENABLED.get_or_init(|| std::env::var_os("LABWC_PANEL_PREVIEW_DEBUG").as_deref() == Some(std::ffi::OsStr::new("1"))) {
        eprintln!("labwc-panel: window preview: {message}");
    }
}

fn supported_format(format: wl_shm::Format) -> bool {
    matches!(
        format,
        wl_shm::Format::Xrgb8888 | wl_shm::Format::Argb8888
            | wl_shm::Format::Xbgr8888 | wl_shm::Format::Abgr8888
    )
}

fn rgba_pixel(format: wl_shm::Format, pixel: [u8; 4]) -> [u8; 4] {
    let [low, green, high, alpha] = pixel;
    match format {
        wl_shm::Format::Xrgb8888 => [high, green, low, 255],
        wl_shm::Format::Argb8888 => [high, green, low, alpha],
        wl_shm::Format::Xbgr8888 => [low, green, high, 255],
        wl_shm::Format::Abgr8888 => [low, green, high, alpha],
        _ => unreachable!("only supported SHM formats are used for capture"),
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct WindowKey {
    pub app_id: String,
    pub title: String,
}

struct Candidate {
    handle: toplevel::ExtForeignToplevelHandleV1,
    key: WindowKey,
    ready: bool,
}

pub(super) struct Preview {
    conn: Connection,
    queue: QueueHandle<Windows>,
    _list: list::ExtForeignToplevelListV1,
    source: source_manager::ExtForeignToplevelImageCaptureSourceManagerV1,
    copy: copy::ExtImageCopyCaptureManagerV1,
    shm: wl_shm::WlShm,
    windows: Vec<Candidate>,
    owner: glib::WeakRef<gtk::Button>,
    timer: Option<glib::SourceId>,
    candidates: VecDeque<toplevel::ExtForeignToplevelHandleV1>,
    capture: Option<Capture>,
    popup: Option<gtk::Popover>,
    actions: Option<Rc<PreviewActions>>,
    close_timer: Option<glib::SourceId>,
    screenshots: WindowScreenshots,
}

impl Preview {
    pub(super) fn bind(
        globals: &GlobalList,
        conn: &Connection,
        queue: &QueueHandle<Windows>,
        screenshots: WindowScreenshots,
    ) -> Option<Rc<RefCell<Self>>> {
        let source = globals.bind(queue, 1..=1, ());
        let copy = globals.bind(queue, 1..=1, ());
        let shm = globals.bind(queue, 1..=1, ());
        let list = globals.bind(queue, 1..=1, ());
        debug(format_args!(
            "protocols: source={}, copy={}, shm={}, window list={}",
            source.is_ok(), copy.is_ok(), shm.is_ok(), list.is_ok(),
        ));
        Some(Rc::new(RefCell::new(Self {
            conn: conn.clone(),
            queue: queue.clone(),
            source: source.ok()?,
            copy: copy.ok()?,
            shm: shm.ok()?,
            _list: list.ok()?,
            windows: Vec::new(),
            owner: glib::WeakRef::new(),
            timer: None,
            candidates: VecDeque::new(),
            capture: None,
            popup: None,
            actions: None,
            close_timer: None,
            screenshots,
        })))
    }

    pub(super) fn attach(
        preview: &Rc<RefCell<Self>>,
        button: &gtk::Button,
        key: &Rc<RefCell<WindowKey>>,
        actions: Rc<PreviewActions>,
    ) {
        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(preview);
        let state = weak.clone();
        let anchor = button.downgrade();
        let key = key.clone();
        motion.connect_enter(move |motion, _, _| {
            let (Some(state), Some(button)) = (state.upgrade(), anchor.upgrade()) else {
                return;
            };
            let Ok(mut preview) = state.try_borrow_mut() else { return };
            if preview.popup.is_some() && preview.owner.upgrade().as_ref() == Some(&button) {
                preview.cancel_close();
                return;
            }
            preview.clear();
            preview.owner.set(Some(&button));
            preview.actions = Some(actions.clone());
            let state = Rc::downgrade(&state);
            let pointer = motion.downgrade();
            let key = key.clone();
            preview.timer = Some(glib::timeout_add_local_once(HOVER_DELAY, move || {
                let Some(state) = state.upgrade() else { return };
                let mut preview = state.borrow_mut();
                preview.timer.take();
                if !pointer.upgrade().is_some_and(|motion| motion.contains_pointer()) {
                    return;
                }
                preview.begin(&key.borrow());
                if preview.capture.is_some() {
                    let state = Rc::downgrade(&state);
                    preview.timer = Some(glib::timeout_add_local_once(CAPTURE_TIMEOUT, move || {
                        if let Some(state) = state.upgrade() {
                            let mut preview = state.borrow_mut();
                            preview.timer.take();
                            debug(format_args!("capture timed out"));
                            preview.clear();
                        }
                    }));
                }
            }));
        });
        let cancel = {
            let state = Rc::downgrade(preview);
            let anchor = button.downgrade();
            move || {
                if let Some(state) = state.upgrade() {
                    let Ok(mut preview) = state.try_borrow_mut() else { return };
                    if anchor.upgrade().is_some_and(|button| preview.owner.upgrade() == Some(button)) {
                        preview.clear();
                    }
                }
            }
        };
        let anchor = button.downgrade();
        motion.connect_leave(move |_| {
            let (Some(state), Some(button)) = (weak.upgrade(), anchor.upgrade()) else { return };
            let Ok(mut preview) = state.try_borrow_mut() else { return };
            if preview.owner.upgrade().as_ref() == Some(&button) {
                if preview.popup.is_some() {
                    preview.close_after_delay(&state);
                } else {
                    preview.clear();
                }
            }
        });
        button.add_controller(motion);
        let clicked = cancel.clone();
        let click = super::gesture(0);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        click.set_propagation_limit(gtk::PropagationLimit::SameNative);
        let anchor = button.downgrade();
        click.connect_pressed(move |_, _, x, y| {
            // The popover is parented to this button, but its clicks must reach its controls.
            if anchor.upgrade().is_some_and(|anchor| {
                x >= 0.0 && y >= 0.0 && x < f64::from(anchor.width()) && y < f64::from(anchor.height())
            }) {
                clicked();
            }
        });
        button.add_controller(click);
        let scrolling = cancel.clone();
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        scroll.set_propagation_phase(gtk::PropagationPhase::Capture);
        scroll.set_propagation_limit(gtk::PropagationLimit::SameNative);
        scroll.connect_scroll(move |_, _, _| {
            scrolling();
            glib::Propagation::Proceed
        });
        button.add_controller(scroll);
        button.connect_unmap(move |_| cancel());
    }

    fn begin(&mut self, key: &WindowKey) {
        if key.app_id.is_empty()
            || !self.owner.upgrade().is_some_and(|button| button.is_mapped() && button.has_tooltip())
        {
            return;
        }
        self.candidates = self.windows.iter()
            .filter(|window| window.ready && window.key == *key && window.handle.is_alive())
            .map(|window| window.handle.clone())
            .collect();
        debug(format_args!("{} matching windows", self.candidates.len()));
        self.next_candidate();
    }

    fn next_candidate(&mut self) {
        self.capture.take();
        if let Some(window) = self.candidates.pop_front() {
            let source = self.source.create_source(&window, &self.queue, ());
            let session = self.copy.create_session(&source, copy::Options::empty(), &self.queue, ());
            self.capture = Some(Capture {
                source,
                session,
                size: None,
                format: None,
                pixels: None,
            });
        }
        let _ = self.conn.flush();
    }

    fn cancel_close(&mut self) {
        if let Some(timer) = self.close_timer.take() {
            timer.remove();
        }
    }

    fn close_after_delay(&mut self, state: &Rc<RefCell<Self>>) {
        self.cancel_close();
        let state = Rc::downgrade(state);
        self.close_timer = Some(glib::timeout_add_local_once(LEAVE_DELAY, move || {
            if let Some(state) = state.upgrade() {
                let mut preview = state.borrow_mut();
                preview.close_timer.take();
                preview.clear();
            }
        }));
    }

    fn clear(&mut self) {
        self.cancel_close();
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
        self.candidates.clear();
        if self.capture.take().is_some() {
            let _ = self.conn.flush();
        }
        if let Some(popup) = self.popup.take() {
            popup.popdown();
            popup.unparent();
        }
        self.owner.set(None);
        self.actions = None;
    }

    fn show(&mut self, state: &Rc<RefCell<Self>>, texture: &gdk::MemoryTexture, image: Rc<CapturedImage>) {
        let Some(button) = self.owner.upgrade().filter(|button| button.is_mapped() && button.has_tooltip())
        else {
            self.clear();
            return;
        };
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
        self.candidates.clear();
        self.capture.take();
        let _ = self.conn.flush();
        let popup = super::popover(&button);
        popup.set_autohide(false);
        super::suppress_tooltip(&button, &popup);

        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(state);
        motion.connect_enter(move |_, _, _| {
            if let Some(state) = weak.upgrade()
                && let Ok(mut preview) = state.try_borrow_mut()
            {
                preview.cancel_close();
            }
        });
        let weak = Rc::downgrade(state);
        motion.connect_leave(move |_| {
            if let Some(state) = weak.upgrade()
                && let Ok(mut preview) = state.try_borrow_mut()
            {
                preview.close_after_delay(&state);
            }
        });
        popup.add_controller(motion);

        let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        row.set_direction(gtk::TextDirection::Ltr);
        let end = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        end.set_direction(gtk::TextDirection::Ltr);
        end.set_halign(gtk::Align::End);
        end.set_hexpand(true);
        if let Some(actions) = &self.actions {
            let weak = Rc::downgrade(state);
            actions.append(&row, &end, &button, move || {
                if let Some(state) = weak.upgrade() {
                    state.borrow_mut().clear();
                }
            });
        }

        let status = gtk::Label::new(None);
        status.set_wrap(true);
        status.set_max_width_chars(38);
        status.set_visible(false);
        let screenshot = icon_button("camera-photo-symbolic", tr("save-window-screenshot"));
        let output = self.screenshots.clone();
        let result_label = status.downgrade();
        screenshot.connect_clicked(move |button| {
            let image = image.clone();
            let output = output.clone();
            let result_label = result_label.clone();
            button.set_sensitive(false);
            let button = button.downgrade();
            glib::spawn_future_local(async move {
                let message = match image.texture(image.size) {
                    Some(texture) => output.save(&texture).await,
                    None => crate::panel::i18n::message(
                        "could-not-read-screenshot",
                        &[("error", tr("error").to_owned())],
                    ),
                };
                if let Some(label) = result_label.upgrade() {
                    label.set_text(&message);
                    label.set_visible(true);
                }
                if let Some(button) = button.upgrade() {
                    button.set_sensitive(true);
                }
            });
        });
        row.append(&screenshot);
        row.append(&end);
        let picture = gtk::Picture::for_paintable(texture);
        picture.set_can_shrink(false);
        body.append(&picture);
        body.append(&status);
        body.append(&row);
        popup.set_child(Some(&body));
        self.popup = Some(popup.clone());
        popup.popup();
    }
}

pub(super) fn icon_button(icon: &str, caption: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.add_css_class("flat");
    button.set_focus_on_click(false);
    button.set_tooltip_text(Some(caption));
    button.update_property(&[gtk::accessible::Property::Label(caption)]);
    button
}

struct Capture {
    source: source::ExtImageCaptureSourceV1,
    session: session::ExtImageCopyCaptureSessionV1,
    size: Option<(u32, u32)>,
    format: Option<wl_shm::Format>,
    pixels: Option<Pixels>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        if let Some(pixels) = &self.pixels {
            pixels.frame.destroy();
            pixels.buffer.destroy();
        }
        self.session.destroy();
        self.source.destroy();
    }
}

struct Pixels {
    frame: frame::ExtImageCopyCaptureFrameV1,
    buffer: wl_buffer::WlBuffer,
    image: Rc<CapturedImage>,
    upright: bool,
}

struct CapturedImage {
    file: File,
    size: (u32, u32),
    format: wl_shm::Format,
}

impl Capture {
    fn start(&mut self, shm: &wl_shm::WlShm, queue: &QueueHandle<Windows>) -> Result<(), &'static str> {
        let (width, height) = self.size.ok_or("missing dimensions")?;
        let format = self.format.ok_or("no supported SHM format")?;
        let stride = width.checked_mul(4).ok_or("invalid stride")?;
        let bytes = u64::from(stride) * u64::from(height);
        if bytes > MAX_CAPTURE_BYTES {
            return Err("buffer exceeds capture limit");
        }
        let fd = rustix::fs::memfd_create(c"labwc-window-preview", rustix::fs::MemfdFlags::CLOEXEC)
            .map_err(|_| "could not create shared buffer")?;
        let file = File::from(fd);
        file.set_len(bytes).map_err(|_| "could not size shared buffer")?;
        debug(format_args!("requesting {width}x{height} frame ({format:?})"));
        let pool = shm.create_pool(file.as_fd(), bytes as i32, queue, ());
        let buffer = pool.create_buffer(0, width as i32, height as i32, stride as i32, format, queue, ());
        pool.destroy();

        let frame = self.session.create_frame(queue, ());
        frame.attach_buffer(&buffer);
        frame.damage_buffer(0, 0, width as i32, height as i32);
        frame.capture();
        self.pixels = Some(Pixels {
            frame,
            buffer,
            image: Rc::new(CapturedImage { file, size: (width, height), format }),
            upright: true,
        });
        Ok(())
    }
}

impl CapturedImage {
    fn thumbnail(&self) -> Option<gdk::MemoryTexture> {
        let (width, height) = self.size;
        let scale = (f64::from(PREVIEW_WIDTH) / f64::from(width))
            .min(f64::from(PREVIEW_HEIGHT) / f64::from(height)).min(1.2);
        let w = (f64::from(width) * scale).round().max(1.0) as u32;
        let h = (f64::from(height) * scale).round().max(1.0) as u32;
        self.texture((w, h))
    }

    fn texture(&self, (w, h): (u32, u32)) -> Option<gdk::MemoryTexture> {
        let (width, height) = self.size;
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        let mut row = vec![0; (width * 4) as usize];
        // Read only rows sampled by the thumbnail, rather than copying the whole window.
        for y in 0..h {
            let source_y = u64::from(y) * u64::from(height) / u64::from(h);
            self.file.read_exact_at(&mut row, source_y * u64::from(width) * 4).ok()?;
            for x in 0..w {
                let offset = (u64::from(x) * u64::from(width) / u64::from(w) * 4) as usize;
                let pixel = row[offset..offset + 4].try_into().unwrap();
                rgba.extend_from_slice(&rgba_pixel(self.format, pixel));
            }
        }
        Some(gdk::MemoryTexture::new(
            w as i32,
            h as i32,
            gdk::MemoryFormat::R8g8b8a8Premultiplied,
            &glib::Bytes::from_owned(rgba),
            (w * 4) as usize,
        ))
    }
}

delegate_noop!(Windows: ignore wl_shm::WlShm);
delegate_noop!(Windows: ignore wl_shm_pool::WlShmPool);
delegate_noop!(Windows: ignore wl_buffer::WlBuffer);
delegate_noop!(Windows: ignore source_manager::ExtForeignToplevelImageCaptureSourceManagerV1);
delegate_noop!(Windows: ignore source::ExtImageCaptureSourceV1);
delegate_noop!(Windows: ignore copy::ExtImageCopyCaptureManagerV1);

impl Dispatch<list::ExtForeignToplevelListV1, ()> for Windows {
    event_created_child!(Windows, list::ExtForeignToplevelListV1, [
        list::EVT_TOPLEVEL_OPCODE => (toplevel::ExtForeignToplevelHandleV1, ())
    ]);

    fn event(state: &mut Self, _: &list::ExtForeignToplevelListV1, event: list::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let Some(preview) = &state.preview else { return };
        match event {
            list::Event::Toplevel { toplevel } => preview.borrow_mut().windows.push(Candidate {
                handle: toplevel,
                key: WindowKey { app_id: String::new(), title: String::new() },
                ready: false,
            }),
            list::Event::Finished => preview.borrow_mut().clear(),
            _ => {}
        }
    }
}

impl Dispatch<toplevel::ExtForeignToplevelHandleV1, ()> for Windows {
    fn event(state: &mut Self, handle: &toplevel::ExtForeignToplevelHandleV1, event: toplevel::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let Some(preview) = &state.preview else { return };
        let mut preview = preview.borrow_mut();
        let Some(index) = preview.windows.iter().position(|window| window.handle == *handle) else { return };
        let candidate = &mut preview.windows[index];
        match event {
            toplevel::Event::Title { title } => candidate.key.title = title,
            toplevel::Event::AppId { app_id } => candidate.key.app_id = app_id,
            toplevel::Event::Done => candidate.ready = true,
            toplevel::Event::Closed => {
                preview.windows.remove(index);
                preview.candidates.retain(|window| window != handle);
                handle.destroy();
            }
            _ => {}
        }
    }
}

impl Dispatch<session::ExtImageCopyCaptureSessionV1, ()> for Windows {
    fn event(state: &mut Self, session: &session::ExtImageCopyCaptureSessionV1, event: session::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let Some(preview) = &state.preview else { return };
        let mut preview = preview.borrow_mut();
        let Preview {capture, shm, queue, ..} = &mut *preview;
        let Some(capture) = capture.as_mut().filter(|capture| capture.session == *session) else { return };
        match event {
            session::Event::BufferSize { width, height } => capture.size = Some((width, height)),
            session::Event::ShmFormat { format } => {
                debug(format_args!("compositor offered SHM format {format:?}"));
                if let WEnum::Value(format) = format
                    && supported_format(format) && capture.format.is_none()
                {
                    capture.format = Some(format);
                }
            }
            session::Event::Done if capture.pixels.is_none() => {
                // The capture source may announce dimensions only after rendering its first scene.
                if !capture.size.is_some_and(|(width, height)| width > 0 && height > 0) {
                    debug(format_args!("waiting for nonzero window dimensions"));
                    return;
                }
                if let Err(error) = capture.start(shm, queue) {
                    debug(format_args!("{error}"));
                    preview.next_candidate();
                }
            }
            session::Event::Stopped => {
                debug(format_args!("compositor stopped the capture session"));
                preview.next_candidate();
            }
            _ => {}
        }
    }
}

impl Dispatch<frame::ExtImageCopyCaptureFrameV1, ()> for Windows {
    fn event(state: &mut Self, frame: &frame::ExtImageCopyCaptureFrameV1, event: frame::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let Some(controller) = &state.preview else { return };
        let mut preview = controller.borrow_mut();
        let Some(pixels) = preview.capture.as_mut().and_then(|capture| capture.pixels.as_mut())
            .filter(|pixels| pixels.frame == *frame) else { return };
        match event {
            frame::Event::Transform { transform } => {
                debug(format_args!("frame transform {transform:?}"));
                pixels.upright = transform == WEnum::Value(wl_output::Transform::Normal);
            }
            frame::Event::Ready => {
                let image = pixels.image.clone();
                if pixels.upright && let Some(texture) = image.thumbnail() {
                    debug(format_args!("showing captured frame"));
                    preview.show(controller, &texture, image);
                } else {
                    debug(format_args!("could not turn the captured frame into a thumbnail"));
                    preview.next_candidate();
                }
            }
            frame::Event::Failed { reason } => {
                debug(format_args!("compositor rejected the frame: {reason:?}"));
                preview.next_candidate();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba_preview_channels_for_wlroots_shm_formats() {
        use wl_shm::Format::*;
        let pixel = [10, 20, 30, 40];
        for (format, expected) in [
            (Xrgb8888, [30, 20, 10, 255]),
            (Argb8888, [30, 20, 10, 40]),
            (Xbgr8888, [10, 20, 30, 255]),
            (Abgr8888, [10, 20, 30, 40]),
        ] {
            assert!(supported_format(format));
            assert_eq!(rgba_pixel(format, pixel), expected);
        }
    }
}
