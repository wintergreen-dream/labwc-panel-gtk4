use super::{
    apps, icon_accent, modules::screenshot::WindowScreenshots,
    window_preview::{Preview, WindowKey},
    task_drag::{TaskDrag, bind_file_hover},
};
use crate::panel::i18n::{message as tr_format, text as tr};
use gtk::{glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    fs::File,
    io::Read,
    os::fd::AsRawFd,
    rc::Rc,
};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, event_created_child,
    globals::registry_queue_init,
    protocol::{wl_keyboard as keyboard, wl_output, wl_registry, wl_seat as seat},
};
use wayland_protocols_wlr::foreign_toplevel::v1::client::{
    zwlr_foreign_toplevel_handle_v1::{self as handle, ZwlrForeignToplevelHandleV1 as Handle},
    zwlr_foreign_toplevel_manager_v1::{self as manager, ZwlrForeignToplevelManagerV1 as Manager},
};
use xkbcommon::xkb;

#[derive(Clone, Default, PartialEq, Eq)]
struct WindowInfo {
    title: String,
    app_id: String,
    active: bool,
    minimized: bool,
    maximized: bool,
    outputs: Vec<wl_output::WlOutput>,
}

fn activate_window(handle: &Handle, seat: Option<&seat::WlSeat>, conn: &Connection) {
    if handle.is_alive() {
        handle.unset_minimized();
        if let Some(seat) = seat {
            handle.activate(seat);
        }
        let _ = conn.flush();
    }
}

fn task_caption<'a>(title: &'a str, app_name: &'a str, app_id: &str) -> &'a str {
    let title = title.trim();
    let app_name = app_name.trim();
    if title.is_empty() {
        return app_name;
    }

    // Some applications include their own name in the window title.
    let names = [
        app_name.to_lowercase(),
        app_id.trim_end_matches(".desktop").to_lowercase(),
    ];
    let is_app_name = |part: &str| {
        let part = part.trim().to_lowercase();
        names.iter().any(|name| !name.is_empty() && *name == part)
    };
    for separator in [" - ", " – ", " — ", " · ", " | ", ": "] {
        if let Some((prefix, caption)) = title.split_once(separator)
            && is_app_name(prefix)
            && !caption.trim().is_empty()
        {
            return caption.trim();
        }
        if let Some((caption, suffix)) = title.rsplit_once(separator)
            && is_app_name(suffix)
            && !caption.trim().is_empty()
        {
            return caption.trim();
        }
    }
    title
}

#[derive(Clone, Copy)]
enum WindowAction {
    Minimize,
    RestoreMinimized,
    Maximize,
    RestoreMaximized,
    Close,
}

impl WindowAction {
    const ALL: [Self; 5] = [
        Self::Minimize, Self::RestoreMinimized, Self::Maximize, Self::RestoreMaximized, Self::Close,
    ];

    fn caption(self) -> &'static str {
        tr(match self {
            Self::Minimize => "minimize",
            Self::RestoreMinimized => "restore-2",
            Self::Maximize => "maximize",
            Self::RestoreMaximized => "restore",
            Self::Close => "close",
        })
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Minimize => "window-minimize-symbolic",
            Self::RestoreMinimized | Self::RestoreMaximized => "window-restore-symbolic",
            Self::Maximize => "window-maximize-symbolic",
            Self::Close => "window-close-symbolic",
        }
    }

    fn available(self, button: &gtk::Button) -> bool {
        match self {
            Self::Minimize => !button.has_css_class("minimized"),
            Self::RestoreMinimized => button.has_css_class("minimized"),
            Self::Maximize => !button.has_css_class("maximized"),
            Self::RestoreMaximized => button.has_css_class("maximized"),
            Self::Close => true,
        }
    }

    fn apply(self, handle: &Handle, conn: &Connection) {
        if !handle.is_alive() {
            return;
        }
        match self {
            Self::Minimize => handle.set_minimized(),
            Self::RestoreMinimized => handle.unset_minimized(),
            Self::Maximize => handle.set_maximized(),
            Self::RestoreMaximized => handle.unset_maximized(),
            Self::Close => handle.close(),
        }
        let _ = conn.flush();
    }
}

pub(super) struct PreviewActions {
    handle: Handle,
    conn: Connection,
    desktop_id: Rc<RefCell<Option<glib::GString>>>,
    launchers: Rc<apps::Launchers>,
}

impl PreviewActions {
    pub(super) fn append(
        &self, start: &gtk::Box, end: &gtk::Box, anchor: &gtk::Button,
        dismiss: impl Fn() + Clone + 'static,
    ) {
        let restore = if anchor.has_css_class("minimized") {
            WindowAction::RestoreMinimized
        } else {
            WindowAction::RestoreMaximized
        };
        for (action, caption) in [
            (WindowAction::Minimize, tr("minimize")),
            (restore, tr("restore")),
            (WindowAction::Close, tr("close")),
        ] {
            let button = super::window_preview::icon_button(action.icon(), caption);
            button.set_sensitive(action.available(anchor));
            if matches!(action, WindowAction::Close) {
                button.remove_css_class("flat");
                button.add_css_class("suggested-action");
            }
            let handle = self.handle.clone();
            let conn = self.conn.clone();
            let dismiss = dismiss.clone();
            button.connect_clicked(move |_| {
                dismiss();
                action.apply(&handle, &conn);
            });
            end.append(&button);
        }
        if let Some(id) = self.desktop_id.borrow().clone() {
            let launchers = self.launchers.clone();
            let (caption, pin) = launchers.action(&id);
            let icon = if pin { "non-starred-symbolic" } else { "starred-symbolic" };
            let button = super::window_preview::icon_button(icon, caption);
            let anchor = anchor.downgrade();
            button.connect_clicked(move |_| {
                dismiss();
                if let Some(anchor) = anchor.upgrade() {
                    let (_, pinned) = launchers.action(&id);
                    launchers.set_from_button(&anchor, &id, pinned);
                }
            });
            start.append(&button);
        }
    }
}

struct TaskButton {
    button: gtk::Button,
    name: gtk::Label,
    image: gtk::Image,
    accent: gtk::CssProvider,
    icon_cell: gtk::CenterBox,
    desktop_id: Rc<RefCell<Option<glib::GString>>>,
    preview_key: Option<Rc<RefCell<WindowKey>>>,
}
struct Task {
    handle: Handle,
    pending: WindowInfo,
    shown: Option<WindowInfo>,
    widget: Option<TaskButton>,
    desktop: WindowDesktop,
    last_outputs: Vec<wl_output::WlOutput>,
}

#[derive(Clone, Copy, PartialEq)]
enum WindowDesktop {
    Normal,
    Hiding,
    Hidden,
    Restoring,
}

#[derive(Clone, Copy, PartialEq)]
enum Desktop {
    Normal,
    Preview,
    Locked,
}

pub struct TaskScroll {
    pub widget: gtk::Box,
    scroller: gtk::ScrolledWindow,
    tasks: gtk::Box,
    backward: gtk::Button,
    forward: gtk::Button,
    step: Cell<i32>,
    pending: Rc<Cell<Option<glib::WeakRef<gtk::Button>>>>,
    drag: Rc<TaskDrag>,
}

impl TaskScroll {
    pub fn new(scroller: &gtk::ScrolledWindow, tasks: &gtk::Box) -> Rc<Self> {
        let arrow = || {
            let button = super::popup_button(None);
            button.add_css_class("task-scroll-arrow");
            button.set_visible(false);
            let icon = gtk::Image::new();
            icon.set_halign(gtk::Align::Center);
            icon.set_valign(gtk::Align::Center);
            button.set_child(Some(&icon));
            button
        };
        let state = Rc::new(Self {
            widget: gtk::Box::new(gtk::Orientation::Horizontal, 0),
            scroller: scroller.clone(),
            tasks: tasks.clone(),
            backward: arrow(),
            forward: arrow(),
            step: Cell::new(0),
            pending: Rc::new(Cell::new(None)),
            drag: TaskDrag::attach(tasks, Some(scroller), |_, _| true),
        });
        state.widget.append(&state.backward);
        state.widget.append(scroller);
        state.widget.append(&state.forward);
        for (button, delta) in [(&state.backward, -1.0), (&state.forward, 1.0)] {
            let weak = Rc::downgrade(&state);
            button.connect_clicked(move |_| {
                if let Some(state) = weak.upgrade() {
                    state.move_by(delta);
                }
            });
        }
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        let weak = Rc::downgrade(&state);
        scroll.connect_scroll(move |_, dx, dy| {
            if let Some(state) = weak.upgrade() {
                state.move_by(if dy.abs() > dx.abs() { dy } else { dx });
            }
            glib::Propagation::Stop
        });
        scroller.add_controller(scroll);
        for (adjustment, orientation) in [
            (scroller.hadjustment(), gtk::Orientation::Horizontal),
            (scroller.vadjustment(), gtk::Orientation::Vertical),
        ] {
            let weak = Rc::downgrade(&state);
            adjustment.connect_changed(move |_| {
                if let Some(state) = weak.upgrade()
                    && state.tasks.orientation() == orientation
                {
                    state.refresh(true);
                }
            });
            let weak = Rc::downgrade(&state);
            adjustment.connect_value_changed(move |_| {
                if let Some(state) = weak.upgrade()
                    && state.tasks.orientation() == orientation
                {
                    state.refresh(false);
                }
            });
        }
        state
    }

    pub fn configure(&self, orientation: gtk::Orientation, step: i32, thickness: i32) {
        let first = self.step.replace(step) == 0;
        let vertical = orientation == gtk::Orientation::Vertical;
        let (width, height) = super::narrow_button_size(thickness, vertical);
        if self.backward.width_request() != width || self.backward.height_request() != height {
            for button in [&self.backward, &self.forward] {
                button.set_size_request(width, height);
                button.child().and_downcast::<gtk::Image>().expect("scroll arrow icon")
                    .set_pixel_size(width.min(height).min(18));
            }
        }
        if !first && self.tasks.orientation() == orientation {
            return;
        }
        self.pending.take();
        self.backward.set_visible(false);
        self.forward.set_visible(false);
        self.tasks.set_orientation(orientation);
        self.widget.set_orientation(orientation);
        let external = gtk::PolicyType::External;
        let never = gtk::PolicyType::Never;
        let (horizontal, vertical_policy) = if vertical {
            (never, external)
        } else {
            (external, never)
        };
        self.scroller.set_policy(horizontal, vertical_policy);
        self.scroller.set_propagate_natural_width(!vertical);
        self.scroller.set_propagate_natural_height(vertical);
        let rtl = self.widget.direction() == gtk::TextDirection::Rtl;
        let buttons = if vertical {
            [
                ("pan-up-symbolic", "task-scroll-up"),
                ("pan-down-symbolic", "task-scroll-down"),
            ]
        } else if rtl {
            [
                ("pan-start-symbolic", "task-scroll-right"),
                ("pan-end-symbolic", "task-scroll-left"),
            ]
        } else {
            [
                ("pan-start-symbolic", "task-scroll-left"),
                ("pan-end-symbolic", "task-scroll-right"),
            ]
        };
        for (button, (icon, caption)) in [&self.backward, &self.forward].into_iter().zip(buttons) {
            let caption = tr(caption);
            button.set_tooltip_text(Some(caption));
            button.update_property(&[gtk::accessible::Property::Label(caption)]);
            button.child().and_downcast::<gtk::Image>().expect("scroll arrow icon")
                .set_icon_name(Some(icon));
        }
    }

    fn adjustment(&self) -> gtk::Adjustment {
        if self.tasks.orientation() == gtk::Orientation::Vertical {
            self.scroller.vadjustment()
        } else {
            self.scroller.hadjustment()
        }
    }

    fn move_by(&self, delta: f64) {
        if delta != 0.0 {
            self.pending.take();
            let adjustment = self.adjustment();
            adjustment.set_value(adjustment.value() + delta * f64::from(self.step.get()));
        }
    }

    fn refresh(&self, update_visibility: bool) {
        let adjustment = self.adjustment();
        let end = adjustment.upper() - adjustment.page_size();
        if update_visibility {
            // Compare with the space available without the arrows to avoid layout oscillation.
            let reserved = if self.backward.is_visible() {
                let length = if self.tasks.orientation() == gtk::Orientation::Vertical {
                    self.backward.height_request()
                } else {
                    self.backward.width_request()
                };
                f64::from(2 * length)
            } else {
                0.0
            };
            let show = end - adjustment.lower() > reserved + 0.5;
            self.backward.set_visible(show);
            self.forward.set_visible(show);
        }
        self.backward.set_sensitive(adjustment.value() > adjustment.lower() + 0.5);
        self.forward.set_sensitive(adjustment.value() < end - 0.5);
    }

    fn reveal(&self, tasks: &gtk::Box, button: &gtk::Button) {
        if self.drag.is_dragging() || self.pending.replace(Some(button.downgrade())).is_some() {
            return;
        }
        let pending = self.pending.clone();
        let adjustment = self.adjustment();
        let orientation = tasks.orientation();
        tasks.add_tick_callback(move |tasks, _| {
            // The tick is before layout. Read bounds after newly appended buttons are allocated.
            let tasks = tasks.downgrade();
            let pending = pending.clone();
            let adjustment = adjustment.clone();
            glib::idle_add_local_once(move || {
                let (Some(tasks), Some(button)) = (
                    tasks.upgrade(),
                    pending.take().and_then(|button| button.upgrade()),
                ) else {
                    return;
                };
                if tasks.orientation() == orientation
                    && button.parent().as_ref() == Some(tasks.upcast_ref())
                    && button.has_css_class("active")
                    && !button.has_css_class("minimized")
                    && let Some(bounds) = button.compute_bounds(&tasks)
                    && adjustment.page_size() > 0.0
                {
                    let (start, length) = if orientation == gtk::Orientation::Vertical {
                        (bounds.y(), bounds.height())
                    } else {
                        (bounds.x(), bounds.width())
                    };
                    if length > 0.0 {
                        let start = f64::from(start) + adjustment.lower();
                        adjustment.clamp_page(start, start + f64::from(length));
                    }
                }
            });
            glib::ControlFlow::Break
        });
    }
}

pub struct Windows {
    pub(super) preview: Option<Rc<RefCell<Preview>>>,
    outputs: HashMap<u32, (wl_output::WlOutput, Option<String>)>,
    output_filter: Option<String>,
    conn: Connection,
    manager: Option<Manager>,
    seat: Option<seat::WlSeat>,
    keyboard: Option<keyboard::WlKeyboard>,
    names: Vec<String>,
    startup_layout: String,
    group: Option<u32>,
    keyboard_label: gtk::Button,
    launchers: Rc<apps::Launchers>,
    tasks: Vec<Task>,
    task_box: gtk::Box,
    task_scroll: Rc<TaskScroll>,
    width: i32,
    height: i32,
    icon_size: i32,
    desktop: Desktop,
    desktop_focus: Option<Handle>,
}

impl Windows {
    pub fn connect(
        tasks: &gtk::Box,
        task_scroll: Rc<TaskScroll>,
        keyboard_label: &gtk::Button,
        width: i32,
        height: i32,
        icon_size: i32,
        launchers: Rc<apps::Launchers>,
        window_previews: bool,
        screenshots: WindowScreenshots,
    ) -> Result<Rc<RefCell<Self>>, Box<dyn std::error::Error>> {
        let startup_layout = startup_layout_name();
        show_layout(keyboard_label, &startup_layout, false);
        let conn = Connection::connect_to_env()?;
        let (globals, mut queue) = registry_queue_init::<Self>(&conn)?;
        let qh = queue.handle();
        let theme = gtk::IconTheme::for_display(&tasks.display());
        // Bind outputs first so the toplevel manager can report output membership.
        let outputs = globals.contents().clone_list().into_iter()
            .filter(|global| global.interface == "wl_output")
            .map(|global| (global.name, (globals.registry().bind(global.name, global.version.min(4), &qh, global.name), None)))
            .collect();
        let mut state = Self {
            outputs,
            output_filter: None,
            preview: window_previews.then(|| Preview::bind(&globals, &conn, &qh, screenshots)).flatten(),
            conn: conn.clone(),
            manager: globals.bind::<Manager, _, _>(&qh, 1..=3, ()).ok(),
            seat: globals.bind::<seat::WlSeat, _, _>(&qh, 1..=7, ()).ok(),
            keyboard: None,
            names: Vec::new(),
            startup_layout,
            group: None,
            keyboard_label: keyboard_label.clone(),
            launchers,
            tasks: Vec::new(),
            task_box: tasks.clone(),
            task_scroll,
            width,
            height,
            icon_size,
            desktop: Desktop::Normal,
            desktop_focus: None,
        };
        if state.manager.is_none() {
            eprintln!(
                "{}",
                tr("the-compositor-does-not-provide-wlr-foreign-toplevel-management")
            );
        }
        queue.roundtrip(&mut state)?;
        let state = Rc::new(RefCell::new(state));
        let weak = Rc::downgrade(&state);
        glib::source::unix_fd_add_local(
            conn.as_fd().as_raw_fd(),
            glib::IOCondition::IN | glib::IOCondition::HUP | glib::IOCondition::ERR,
            move |_, flags| {
                let Some(state) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                if flags.intersects(glib::IOCondition::HUP | glib::IOCondition::ERR) {
                    return glib::ControlFlow::Break;
                }
                if let Some(guard) = queue.prepare_read()
                    && let Err(error) = guard.read()
                    && !matches!(&error, wayland_client::backend::WaylandError::Io(e) if e.kind() == std::io::ErrorKind::WouldBlock)
                {
                    eprintln!(
                        "{}",
                        tr_format("connection-to-labwc", &[("error", format!("{}", error))])
                    );
                    return glib::ControlFlow::Break;
                }
                if let Err(error) = queue.dispatch_pending(&mut state.borrow_mut()) {
                    eprintln!(
                        "{}",
                        tr_format("labwc-events", &[("error", format!("{}", error))])
                    );
                    return glib::ControlFlow::Break;
                }
                let _ = conn.flush();
                glib::ControlFlow::Continue
            },
        );
        let weak = Rc::downgrade(&state);
        theme.connect_changed(move |_| {
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(state) = weak.upgrade() {
                    let state = state.borrow();
                    for widget in state.tasks.iter().filter_map(|task| task.widget.as_ref()) {
                        icon_accent::apply(
                            &widget.button,
                            widget.image.gicon().as_ref(),
                            &widget.accent,
                        );
                    }
                }
            });
        });
        Ok(state)
    }

    pub(super) fn set_output_filter(&mut self, connector: Option<&str>) {
        if self.output_filter.as_deref() != connector {
            self.output_filter = connector.map(str::to_owned);
            self.refresh_output_filter();
        }
    }

    fn refresh_output_filter(&self) {
        for task in &self.tasks {
            if let Some(widget) = &task.widget {
                widget.button.set_visible(self.on_panel_output(&task.last_outputs));
            }
        }
    }

    fn on_panel_output(&self, outputs: &[wl_output::WlOutput]) -> bool {
        let names = outputs.iter().filter_map(|output| {
            self.outputs.values().find(|(bound, _)| bound == output)
                .and_then(|(_, name)| name.as_deref())
        });
        on_output(self.output_filter.as_deref(), names)
    }

    pub fn matching(&self, id: &str) -> Vec<(Handle, String, bool)> {
        self.tasks
            .iter()
            .filter_map(|task| {
                let widget = task.widget.as_ref()?;
                (widget.desktop_id.borrow().as_deref() == Some(id) && task.handle.is_alive()).then(
                    || {
                        (
                            task.handle.clone(),
                            widget.name.text().to_string(),
                            task.shown.as_ref().is_some_and(|info| info.active),
                        )
                    },
                )
            })
            .collect()
    }

    pub fn activate_panel_settings(&self) -> bool {
        if let Some(task) = self.tasks.iter().find(|task| {
            task.handle.is_alive()
                && task
                    .shown
                    .as_ref()
                    .is_some_and(|info| info.app_id == "labwc-panel-settings")
        }) {
            self.activate(&task.handle);
            true
        } else {
            false
        }
    }

    pub fn activate(&self, handle: &Handle) {
        activate_window(handle, self.seat.as_ref(), &self.conn);
    }

    pub fn layouts(&self) -> (&[String], Option<usize>) {
        (
            &self.names,
            self.group
                .map(|group| group as usize)
                .filter(|&group| group < self.names.len()),
        )
    }

    pub fn resize(&mut self, width: i32, height: i32, icon_size: i32) {
        self.width = width;
        self.height = height;
        self.icon_size = icon_size;
        let vertical = self.task_box.orientation() == gtk::Orientation::Vertical;
        let cell_width = if vertical { height } else { height.min(width - 16) };
        for widget in self.tasks.iter().filter_map(|task| task.widget.as_ref()) {
            widget.button.set_size_request(
                if vertical { height } else { width },
                height,
            );
            widget.name.set_visible(!vertical);
            widget.icon_cell.set_size_request(cell_width, cell_width);
            widget.image.set_pixel_size(super::panel_icon_size(
                height,
                self.icon_size.min(cell_width - 6),
            ));
        }
    }

    fn widget(&self, info: &WindowInfo, handle: &Handle) -> TaskButton {
        let button = super::popup_button(None);
        button.add_css_class("task");
        let pending = self.task_scroll.pending.clone();
        self.task_scroll.drag.bind(&button, move || {
            pending.take();
        });
        let vertical = self.task_box.orientation() == gtk::Orientation::Vertical;
        button.set_size_request(
            if vertical { self.height } else { self.width },
            self.height,
        );
        button.set_hexpand(false);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let icon_cell = gtk::CenterBox::new();
        let cell_width = if vertical { self.height } else { self.height.min(self.width - 16) };
        icon_cell.set_size_request(cell_width, cell_width);
        let image = super::panel_icon(self.height, self.icon_size.min(cell_width - 6));
        icon_cell.set_center_widget(Some(&image));
        let name = gtk::Label::new(None);
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        name.set_max_width_chars(1);
        name.set_hexpand(true);
        name.set_xalign(0.0);
        name.set_visible(!vertical);
        row.append(&icon_cell);
        row.append(&name);
        button.set_child(Some(&row));
        let action_handle = handle.clone();
        let seat = self.seat.clone();
        let conn = self.conn.clone();
        let drop_handle = handle.clone();
        let drop_seat = seat.clone();
        let drop_conn = conn.clone();
        bind_file_hover(&button, move || {
            activate_window(&drop_handle, drop_seat.as_ref(), &drop_conn);
        });
        let active = std::rc::Rc::new(std::cell::Cell::new(info.active));
        let active_for_click = active.clone();
        button.connect_clicked(move |_| {
            if !action_handle.is_alive() {
                return;
            }
            if active_for_click.get() {
                action_handle.set_minimized();
                let _ = conn.flush();
            } else {
                activate_window(&action_handle, seat.as_ref(), &conn);
            }
        });
        button.connect_notify_local(Some("css-classes"), move |button, _| {
            active.set(button.has_css_class("active"))
        });

        let popover = super::popover(&button);
        super::suppress_tooltip(&button, &popover);
        let menu = gtk::Box::new(gtk::Orientation::Vertical, 0);
        popover.set_child(Some(&menu));
        let actions = WindowAction::ALL.map(|action| {
            let item = gtk::Button::with_label(action.caption());
            let handle = handle.clone();
            let conn = self.conn.clone();
            let popup = popover.downgrade();
            item.connect_clicked(move |_| {
                if let Some(popup) = popup.upgrade() {
                    popup.popdown();
                }
                action.apply(&handle, &conn);
            });
            menu.append(&item);
            (item, action)
        });
        let pin = gtk::Button::new();
        pin.add_css_class("flat");
        menu.prepend(&pin);
        let desktop_id = Rc::new(RefCell::new(None::<glib::GString>));
        let id = desktop_id.clone();
        let launchers = self.launchers.clone();
        let close = popover.downgrade();
        let anchor = button.downgrade();
        pin.connect_clicked(move |_| {
            if let Some(popup) = close.upgrade() {
                popup.popdown();
            }
            if let (Some(button), Some(id)) = (anchor.upgrade(), id.borrow().as_ref()) {
                let (_, pinned) = launchers.action(id);
                launchers.set_from_button(&button, id, pinned);
            }
        });
        let menu_button = button.downgrade();
        let id = desktop_id.clone();
        let launchers = self.launchers.clone();
        let click = super::gesture(3);
        click.connect_pressed(move |_, _, _, _| {
            let Some(button) = menu_button.upgrade() else {
                return;
            };
            if popover.is_visible() {
                popover.popdown();
                return;
            }
            for (item, action) in &actions {
                item.set_visible(action.available(&button));
            }
            let id = id.borrow();
            pin.set_visible(id.is_some());
            if let Some(id) = id.as_ref() {
                pin.set_label(launchers.action(id).0);
            }
            popover.popup();
        });
        button.add_controller(click);
        let preview_key = self.preview.as_ref().map(|preview| {
            let key = Rc::new(RefCell::new(WindowKey {
                app_id: info.app_id.clone(),
                title: info.title.clone(),
            }));
            Preview::attach(preview, &button, &key, Rc::new(PreviewActions {
                handle: handle.clone(),
                conn: self.conn.clone(),
                desktop_id: desktop_id.clone(),
                launchers: self.launchers.clone(),
            }));
            key
        });
        let accent = icon_accent::style_for(&button);
        TaskButton {
            button,
            name,
            image,
            accent,
            icon_cell,
            desktop_id,
            preview_key,
        }
    }

    fn update(&mut self, handle: &Handle) {
        let Some(index) = self.tasks.iter().position(|task| task.handle == *handle) else {
            return;
        };
        if self.tasks[index].shown.as_ref() == Some(&self.tasks[index].pending) {
            return;
        }
        let info = self.tasks[index].pending.clone();
        if self.tasks[index].widget.is_none() {
            let widget = self.widget(&info, handle);
            self.task_box.append(&widget.button);
            self.tasks[index].widget = Some(widget);
        }
        if !info.outputs.is_empty() {
            self.tasks[index].last_outputs.clone_from(&info.outputs);
        }
        let visible = self.on_panel_output(&self.tasks[index].last_outputs);
        let task = &mut self.tasks[index];
        let newly_active = info.active
            && !info.minimized
            && task
                .shown
                .as_ref()
                .is_none_or(|previous| !previous.active || previous.minimized);
        let widget = task.widget.as_ref().unwrap();
        let app = apps::resolve(&info.app_id);
        widget
            .desktop_id
            .replace(app.as_ref().and_then(|app| app.id()));
        let app_name = app
            .as_ref()
            .map(|app| app.display_name())
            .filter(|name| !name.trim().is_empty());
        let app_name = app_name.as_deref().unwrap_or(&info.app_id);
        let title = task_caption(&info.title, app_name, &info.app_id);
        if let Some(key) = &widget.preview_key {
            let mut key = key.borrow_mut();
            key.app_id.clone_from(&info.app_id);
            key.title.clone_from(&info.title);
        }
        widget.name.set_text(title);
        if widget.button.tooltip_text().as_deref() != Some(title) {
            widget.button.set_tooltip_text(Some(title));
        }
        if task
            .shown
            .as_ref()
            .is_none_or(|old| old.app_id != info.app_id)
        {
            let icon = app.and_then(|app| app.icon());
            icon_accent::apply(&widget.button, icon.as_ref(), &widget.accent);
            if let Some(icon) = icon {
                widget.image.set_from_gicon(&icon);
            } else {
                widget.image.set_icon_name(Some("application-x-executable"));
            }
        }
        for (class, enabled) in [
            ("active", info.active),
            ("minimized", info.minimized),
            ("maximized", info.maximized),
        ] {
            if enabled {
                widget.button.add_css_class(class)
            } else {
                widget.button.remove_css_class(class)
            }
        }
        if info.active {
            widget
                .button
                .set_state_flags(gtk::StateFlags::CHECKED, false);
        } else {
            widget.button.unset_state_flags(gtk::StateFlags::CHECKED);
        }
        task.desktop = match task.desktop {
            WindowDesktop::Hiding if info.minimized => WindowDesktop::Hidden,
            WindowDesktop::Hidden | WindowDesktop::Restoring if !info.minimized => {
                WindowDesktop::Normal
            }
            state => state,
        };
        widget.button.set_visible(visible);
        if newly_active && visible {
            self.task_scroll.reveal(&self.task_box, &widget.button);
        }
        task.shown = Some(info);
    }

    fn layout(&self) {
        let active = self.group.and_then(|group| self.names.get(group as usize));
        let name = active
            .or_else(|| self.names.first())
            .unwrap_or(&self.startup_layout);
        show_layout(&self.keyboard_label, name, active.is_some());
    }

    fn hide_windows(&mut self) {
        self.desktop_focus = None;
        for task in &mut self.tasks {
            if let Some(info) = &task.shown
                && (!info.minimized || task.desktop == WindowDesktop::Restoring)
            {
                if info.active {
                    self.desktop_focus = Some(task.handle.clone());
                }
                task.handle.set_minimized();
                task.desktop = WindowDesktop::Hiding;
            }
        }
        let _ = self.conn.flush();
    }

    fn restore(&mut self) {
        let mut restore_focus = false;
        let mut other_active = false;
        for task in &mut self.tasks {
            if matches!(task.desktop, WindowDesktop::Hiding | WindowDesktop::Hidden) {
                task.handle.unset_minimized();
                task.desktop = WindowDesktop::Restoring;
                restore_focus |= self.desktop_focus.as_ref() == Some(&task.handle);
            } else {
                other_active |= task
                    .shown
                    .as_ref()
                    .is_some_and(|info| info.active && !info.minimized);
            }
        }
        if let Some(handle) = self.desktop_focus.take()
            && let Some(seat) = &self.seat
            && restore_focus
            && !other_active
        {
            handle.activate(seat);
        }
        let _ = self.conn.flush();
        self.desktop = Desktop::Normal;
    }

    pub fn preview(&mut self, enter: bool) {
        if enter && self.desktop == Desktop::Normal {
            self.hide_windows();
            self.desktop = Desktop::Preview;
        } else if !enter && self.desktop == Desktop::Preview {
            self.restore();
        }
    }

    pub fn shutdown(&mut self) {
        self.restore();
    }

    pub fn toggle(&mut self) {
        match self.desktop {
            Desktop::Normal => {
                self.hide_windows();
                self.desktop = Desktop::Locked;
            }
            Desktop::Preview => self.desktop = Desktop::Locked,
            Desktop::Locked => self.restore(),
        }
    }
}

fn startup_layout_name() -> String {
    let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    // Empty rule names let libxkbcommon use the session's XKB_DEFAULT_* settings.
    xkb::Keymap::new_from_names(&context, "", "", "", "", None, xkb::KEYMAP_COMPILE_NO_FLAGS)
        .filter(|map| map.num_layouts() > 0)
        .map_or_else(
            || "English (US)".into(),
            |map| map.layout_get_name(0).to_owned(),
        )
}

fn show_layout(button: &gtk::Button, name: &str, confirmed: bool) {
    let abbreviation = if name.starts_with("English") {
        "EN".into()
    } else if name.starts_with("Russian") {
        "RU".into()
    } else if name.starts_with("Kazakh") {
        "KZ".into()
    } else {
        name.chars().take(2).collect::<String>().to_uppercase()
    };
    super::text_indicator_parts(button)
        .1
        .set_text(&abbreviation);
    if confirmed {
        button.set_tooltip_text(Some(name));
    } else {
        button.set_tooltip_text(Some(&tr_format(
            "initial-keyboard-layout",
            &[("name", format!("{}", name))],
        )));
    }
}

impl Drop for Windows {
    fn drop(&mut self) {
        self.restore();
    }
}

fn on_output<'a>(target: Option<&str>, mut names: impl Iterator<Item = &'a str>) -> bool {
    let Some(target) = target else { return true };
    let Some(first) = names.next() else { return true };
    first == target || names.any(|name| name == target)
}

impl Dispatch<wl_registry::WlRegistry, wayland_client::globals::GlobalListContents> for Windows {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &wayland_client::globals::GlobalListContents,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global { name, interface, version } if interface == "wl_output" => {
                state.outputs.entry(name).or_insert_with(|| (registry.bind(name, version.min(4), qh, name), None));
            }
            wl_registry::Event::GlobalRemove { name } => {
                if let Some((output, _)) = state.outputs.remove(&name) {
                    // Keep the proxy until the next dispatch flushes the release.
                    if output.version() >= 3 {
                        output.release();
                    }
                    for task in &mut state.tasks {
                        task.pending.outputs.retain(|item| *item != output);
                        task.last_outputs.retain(|item| *item != output);
                    }
                    state.refresh_output_filter();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, u32> for Windows {
    fn event(
        state: &mut Self, _: &wl_output::WlOutput, event: wl_output::Event, id: &u32,
        _: &Connection, _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = event
            && let Some((_, connector)) = state.outputs.get_mut(id)
        {
            *connector = Some(name);
            state.refresh_output_filter();
        }
    }
}

impl Dispatch<seat::WlSeat, ()> for Windows {
    fn event(
        state: &mut Self,
        seat: &seat::WlSeat,
        event: seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let seat::Event::Capabilities {
            capabilities: wayland_client::WEnum::Value(caps),
        } = event
        {
            if caps.contains(seat::Capability::Keyboard) && state.keyboard.is_none() {
                state.keyboard = Some(seat.get_keyboard(qh, ()));
            } else if !caps.contains(seat::Capability::Keyboard)
                && let Some(keyboard) = state.keyboard.take()
            {
                if keyboard.version() >= 3 {
                    keyboard.release();
                }
                state.names.clear();
                state.group = None;
                state.layout();
            }
        }
    }
}

impl Dispatch<keyboard::WlKeyboard, ()> for Windows {
    fn event(
        state: &mut Self,
        _: &keyboard::WlKeyboard,
        event: keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            keyboard::Event::Keymap {
                format: wayland_client::WEnum::Value(keyboard::KeymapFormat::XkbV1),
                fd,
                size,
            } if (2..=16 * 1024 * 1024).contains(&size) => {
                let mut bytes = Vec::new();
                state.names.clear();
                if File::from(fd)
                    .take(size as u64)
                    .read_to_end(&mut bytes)
                    .is_ok()
                {
                    if bytes.last() == Some(&0) {
                        bytes.pop();
                    }
                    if let Ok(text) = String::from_utf8(bytes) {
                        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
                        if let Some(keymap) = xkb::Keymap::new_from_string(
                            &context,
                            text,
                            xkb::KEYMAP_FORMAT_TEXT_V1,
                            xkb::KEYMAP_COMPILE_NO_FLAGS,
                        ) {
                            state.names.extend(
                                (0..keymap.num_layouts())
                                    .map(|i| keymap.layout_get_name(i).to_owned()),
                            );
                        }
                    }
                }
                state.group = (state.names.len() == 1).then_some(0);
                state.layout();
            }
            keyboard::Event::Modifiers { group, .. } => {
                state.group = Some(group);
                state.layout();
            }
            _ => {}
        }
    }
}

impl Dispatch<Manager, ()> for Windows {
    event_created_child!(Windows, Manager, [manager::EVT_TOPLEVEL_OPCODE => (Handle, ())]);
    fn event(
        state: &mut Self,
        _: &Manager,
        event: manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            manager::Event::Toplevel { toplevel } => state.tasks.push(Task {
                handle: toplevel,
                pending: WindowInfo::default(),
                shown: None,
                widget: None,
                desktop: WindowDesktop::Normal,
                last_outputs: Vec::new(),
            }),
            manager::Event::Finished => state.manager = None,
            _ => {}
        }
    }
}

impl Dispatch<Handle, ()> for Windows {
    fn event(
        state: &mut Self,
        handle: &Handle,
        event: handle::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(task) = state.tasks.iter_mut().find(|task| task.handle == *handle) else {
            return;
        };
        match event {
            handle::Event::Title { title } => task.pending.title = title,
            handle::Event::AppId { app_id } => task.pending.app_id = app_id,
            handle::Event::State { state: flags } => {
                let mut flags = flags
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .copied()
                    .map(u32::from_ne_bytes);
                task.pending.active = false;
                task.pending.minimized = false;
                task.pending.maximized = false;
                for flag in &mut flags {
                    if flag == handle::State::Activated as u32 {
                        task.pending.active = true;
                    }
                    if flag == handle::State::Minimized as u32 {
                        task.pending.minimized = true;
                    }
                    if flag == handle::State::Maximized as u32 {
                        task.pending.maximized = true;
                    }
                }
            }
            handle::Event::OutputEnter { output } => {
                if !task.pending.outputs.contains(&output) {
                    task.pending.outputs.push(output);
                }
            }
            handle::Event::OutputLeave { output } => task.pending.outputs.retain(|item| *item != output),
            handle::Event::Done => state.update(handle),
            handle::Event::Closed => {
                if let Some(widget) = &task.widget {
                    state.task_box.remove(&widget.button);
                }
                if state.desktop_focus.as_ref() == Some(handle) {
                    state.desktop_focus = None;
                }
                state.tasks.retain(|task| task.handle != *handle);
                handle.destroy();
            }
            _ => {}
        }
    }
}

use std::os::fd::AsFd;

#[cfg(test)]
mod tests {
    use super::{on_output, task_caption};

    #[test]
    fn taskbar_output_filter_handles_spanning_windows_and_missing_output_metadata() {
        assert!(on_output(Some("eDP-1"), ["DP-1", "eDP-1"].into_iter()));
        assert!(!on_output(Some("eDP-1"), ["DP-1"].into_iter()));
        assert!(on_output(Some("eDP-1"), std::iter::empty()));
        assert!(on_output(None, ["DP-1"].into_iter()));
    }

    #[test]
    fn taskbar_caption_uses_the_document_or_session_title() {
        for (title, expected) in [
            ("notes.txt", "notes.txt"),
            ("Notes — GEANY", "Notes"),
            ("Geany: shell - dev", "shell - dev"),
            ("Notes about Geany", "Notes about Geany"),
            ("Notes - geany", "Notes"),
            ("Notes - Firefox", "Notes - Firefox"),
            ("Geany", "Geany"),
            ("  ", "Geany"),
        ] {
            assert_eq!(task_caption(title, "Geany", "geany.desktop"), expected);
        }
        assert_eq!(
            task_caption("", "org.example.App", "org.example.App"),
            "org.example.App"
        );
    }
}
