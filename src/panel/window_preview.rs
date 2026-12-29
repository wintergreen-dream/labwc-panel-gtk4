use super::{tooltip, windows::Windows};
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
const CAPTURE_TIMEOUT: Duration = Duration::from_millis(900);
const MAX_CAPTURE_BYTES: u64 = 32 * 1024 * 1024;
const PREVIEW_WIDTH: u32 = 240;
const PREVIEW_HEIGHT: u32 = 152;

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
}

impl Preview {
    pub(super) fn bind(
        globals: &GlobalList,
        conn: &Connection,
        queue: &QueueHandle<Windows>,
    ) -> Option<Rc<RefCell<Self>>> {
        Some(Rc::new(RefCell::new(Self {
            conn: conn.clone(),
            queue: queue.clone(),
            source: globals.bind(queue, 1..=1, ()).ok()?,
            copy: globals.bind(queue, 1..=1, ()).ok()?,
            shm: globals.bind(queue, 1..=1, ()).ok()?,
            _list: globals.bind(queue, 1..=1, ()).ok()?,
            windows: Vec::new(),
            owner: glib::WeakRef::new(),
            timer: None,
            candidates: VecDeque::new(),
            capture: None,
            popup: None,
        })))
    }

    pub(super) fn attach(
        preview: &Rc<RefCell<Self>>,
        button: &gtk::Button,
        key: &Rc<RefCell<WindowKey>>,
    ) {
        let motion = gtk::EventControllerMotion::new();
        let state = Rc::downgrade(preview);
        let anchor = button.downgrade();
        let key = key.clone();
        motion.connect_enter(move |motion, _, _| {
            let (Some(state), Some(button)) = (state.upgrade(), anchor.upgrade()) else {
                return;
            };
            let mut preview = state.borrow_mut();
            preview.clear();
            preview.owner.set(Some(&button));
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
                    let mut preview = state.borrow_mut();
                    if anchor.upgrade().is_some_and(|button| preview.owner.upgrade() == Some(button)) {
                        preview.clear();
                    }
                }
            }
        };
        let leave = cancel.clone();
        motion.connect_leave(move |_| leave());
        button.add_controller(motion);
        let clicked = cancel.clone();
        let click = super::gesture(0);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        click.connect_pressed(move |_, _, _, _| clicked());
        button.add_controller(click);
        let scrolling = cancel.clone();
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        scroll.set_propagation_phase(gtk::PropagationPhase::Capture);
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
                xrgb: false,
                argb: false,
                pixels: None,
            });
        }
        let _ = self.conn.flush();
    }

    fn clear(&mut self) {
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
    }

    fn show(&mut self, texture: &gdk::MemoryTexture) {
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
        let popup = tooltip::passive_popup(&button);
        super::suppress_tooltip(&button, &popup);
        let picture = gtk::Picture::for_paintable(texture);
        picture.set_can_shrink(false);
        popup.set_child(Some(&picture));
        self.popup = Some(popup.clone());
        popup.popup();
    }
}

struct Capture {
    source: source::ExtImageCaptureSourceV1,
    session: session::ExtImageCopyCaptureSessionV1,
    size: Option<(u32, u32)>,
    xrgb: bool,
    argb: bool,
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
    file: File,
    size: (u32, u32),
    alpha: bool,
    upright: bool,
}

impl Capture {
    fn start(&mut self, shm: &wl_shm::WlShm, queue: &QueueHandle<Windows>) -> Option<()> {
        let (width, height) = self.size?;
        if width == 0 || height == 0 || (!self.xrgb && !self.argb) {
            return None;
        }
        let stride = width.checked_mul(4)?;
        let bytes = u64::from(stride) * u64::from(height);
        if bytes > MAX_CAPTURE_BYTES {
            return None;
        }
        let fd = rustix::fs::memfd_create(c"labwc-window-preview", rustix::fs::MemfdFlags::CLOEXEC).ok()?;
        let file = File::from(fd);
        file.set_len(bytes).ok()?;
        let pool = shm.create_pool(file.as_fd(), bytes as i32, queue, ());
        let format = if self.xrgb { wl_shm::Format::Xrgb8888 } else { wl_shm::Format::Argb8888 };
        let buffer = pool.create_buffer(0, width as i32, height as i32, stride as i32, format, queue, ());
        pool.destroy();

        let frame = self.session.create_frame(queue, ());
        frame.attach_buffer(&buffer);
        frame.damage_buffer(0, 0, width as i32, height as i32);
        frame.capture();
        self.pixels = Some(Pixels {
            frame,
            buffer,
            file,
            size: (width, height),
            alpha: !self.xrgb,
            upright: true,
        });
        Some(())
    }
}

impl Pixels {
    fn thumbnail(&self) -> Option<gdk::MemoryTexture> {
        if !self.upright {
            return None;
        }
        let (width, height) = self.size;
        let scale = (f64::from(PREVIEW_WIDTH) / f64::from(width))
            .min(f64::from(PREVIEW_HEIGHT) / f64::from(height)).min(1.0);
        let w = (f64::from(width) * scale).round().max(1.0) as u32;
        let h = (f64::from(height) * scale).round().max(1.0) as u32;
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        let mut row = vec![0; (width * 4) as usize];
        // Read only rows sampled by the thumbnail, rather than copying the whole window.
        for y in 0..h {
            let source_y = u64::from(y) * u64::from(height) / u64::from(h);
            self.file.read_exact_at(&mut row, source_y * u64::from(width) * 4).ok()?;
            for x in 0..w {
                let offset = (u64::from(x) * u64::from(width) / u64::from(w) * 4) as usize;
                let pixel = u32::from_ne_bytes(row[offset..offset + 4].try_into().unwrap());
                let [alpha, red, green, blue] = pixel.to_be_bytes();
                rgba.extend_from_slice(&[red, green, blue, if self.alpha { alpha } else { 255 }]);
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
            session::Event::ShmFormat { format: WEnum::Value(wl_shm::Format::Xrgb8888) } => capture.xrgb = true,
            session::Event::ShmFormat { format: WEnum::Value(wl_shm::Format::Argb8888) } => capture.argb = true,
            session::Event::Done if capture.pixels.is_none() => {
                if capture.start(shm, queue).is_none() {
                    preview.next_candidate();
                }
            }
            session::Event::Stopped => preview.next_candidate(),
            _ => {}
        }
    }
}

impl Dispatch<frame::ExtImageCopyCaptureFrameV1, ()> for Windows {
    fn event(state: &mut Self, frame: &frame::ExtImageCopyCaptureFrameV1, event: frame::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let Some(preview) = &state.preview else { return };
        let mut preview = preview.borrow_mut();
        let Some(pixels) = preview.capture.as_mut().and_then(|capture| capture.pixels.as_mut())
            .filter(|pixels| pixels.frame == *frame) else { return };
        match event {
            frame::Event::Transform { transform } => {
                pixels.upright = transform == WEnum::Value(wl_output::Transform::Normal);
            }
            frame::Event::Ready => {
                if let Some(texture) = pixels.thumbnail() {
                    preview.show(&texture);
                } else {
                    preview.next_candidate();
                }
            }
            frame::Event::Failed { .. } => preview.next_candidate(),
            _ => {}
        }
    }
}
