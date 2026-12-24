use crate::panel::i18n::{message as tr_format, text as tr};
mod apps;
mod config;
mod desktop_session;
mod displays;
mod i18n;
mod icon_accent;
mod indicator_drag;
mod keyboard_menu;
mod menu;
mod menu_drag;
mod modules;
mod settings;
mod settings_process;
mod task_drag;
mod theme;
mod theme_studio;
mod tooltip;
mod tray;
mod windows;

use chrono::{Datelike, Local};
use gtk::{gdk, gio, glib, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::{
    any::Any,
    cell::{Cell, OnceCell, RefCell},
    collections::HashSet,
    error::Error,
    rc::Rc,
    time::Duration,
};

pub fn gesture(button: u32) -> gtk::GestureClick {
    gtk::GestureClick::builder().button(button).build()
}

mod button_impl {
    use gtk::{glib, prelude::*, subclass::prelude::*};

    #[derive(Default, glib::Properties)]
    #[properties(wrapper_type = super::PanelButton)]
    pub struct PanelButton {
        #[property(get, set)]
        tray_summary: std::cell::RefCell<String>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PanelButton {
        const NAME: &'static str = "LabwcSuitePanelButton";
        type Type = super::PanelButton;
        type ParentType = gtk::Button;
    }

    #[glib::derived_properties]
    impl ObjectImpl for PanelButton {
        fn dispose(&self) {
            let mut child = self.obj().first_child();
            while let Some(widget) = child {
                child = widget.next_sibling();
                if let Ok(popover) = widget.downcast::<gtk::Popover>() {
                    popover.unparent();
                }
            }
        }
    }

    impl WidgetImpl for PanelButton {}
    impl ButtonImpl for PanelButton {}
}

glib::wrapper! {
    pub struct PanelButton(ObjectSubclass<button_impl::PanelButton>)
        @extends gtk::Button, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Actionable;
}

pub fn popup_button(label: Option<&str>) -> gtk::Button {
    let button: PanelButton = glib::Object::new();
    if let Some(label) = label {
        button.set_label(label);
    }
    button.add_css_class("panel-button");
    button.add_css_class("flat");
    tooltip::attach(button.upcast_ref());
    button.upcast()
}

fn set_tray_summary(button: &gtk::Button, text: &str) {
    if let Some(button) = button.downcast_ref::<PanelButton>() {
        button.set_tray_summary(text);
    }
}

fn text_indicator(text: &str, icon_name: &str) -> gtk::Button {
    let button = popup_button(None);
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    content.set_halign(gtk::Align::Center);
    content.set_valign(gtk::Align::Center);
    let icon = gtk::Image::from_icon_name(icon_name);
    icon.set_visible(false);
    content.append(&icon);
    content.append(&gtk::Label::new(Some(text)));
    button.set_child(Some(&content));
    button
}

fn text_indicator_parts(button: &gtk::Button) -> (gtk::Image, gtk::Label) {
    let content = button.child().expect("text indicator content");
    (
        content
            .first_child()
            .and_downcast()
            .expect("text indicator icon"),
        content
            .last_child()
            .and_downcast()
            .expect("text indicator label"),
    )
}

pub fn popover(parent: &impl IsA<gtk::Widget>) -> gtk::Popover {
    let popup = gtk::Popover::builder()
        .position(gtk::PositionType::Top)
        .autohide(true)
        .has_arrow(false)
        .build();
    popup.add_css_class("labwc-panel-popover");
    popup.set_offset(0, -6);
    popup.set_parent(parent);
    popup.connect_show(|popup| {
        let root = popup.root().and_downcast::<gtk::Window>();
        let has = |class| root.as_ref().is_some_and(|window| window.has_css_class(class));
        let (position, x, y) = if has("panel-top") {
            (gtk::PositionType::Bottom, 0, 6)
        } else if has("panel-left") {
            (gtk::PositionType::Right, 6, 0)
        } else if has("panel-right") {
            (gtk::PositionType::Left, -6, 0)
        } else {
            (gtk::PositionType::Top, 0, -6)
        };
        popup.set_position(position);
        popup.set_offset(x, y);
    });
    popup
}

fn suppress_tooltip(button: &gtk::Button, popup: &gtk::Popover) {
    let anchor = button.downgrade();
    let restore = anchor.clone();
    popup.connect_show(move |_| {
        if let Some(button) = anchor.upgrade() {
            button.set_has_tooltip(false);
        }
    });
    popup.connect_hide(move |_| {
        if let Some(button) = restore.upgrade() {
            button.set_has_tooltip(true);
        }
    });
}

fn keyboard_popover_toggle(win: &gtk::Window, popup: &gtk::Popover) -> impl Fn() + Clone + use<> {
    let owner = win.downgrade();
    let close_owner = owner.clone();
    popup.connect_hide(move |popup| {
        if !tray::enclosing_popup(popup).is_some_and(|tray| tray.is_visible())
            && let Some(win) = close_owner.upgrade()
        {
            win.set_keyboard_mode(KeyboardMode::None);
        }
    });
    let popup = popup.downgrade();
    let opening = Rc::new(Cell::new(false));
    move || {
        let Some(control) = popup.upgrade() else {
            return;
        };
        if control.is_visible() {
            control.popdown();
        } else if tray::enclosing_popup(&control).is_some_and(|tray| tray.is_visible()) {
            control.popup();
        } else if !opening.replace(true) {
            if let Some(win) = owner.upgrade() {
                win.set_keyboard_mode(KeyboardMode::Exclusive);
            }
            // Let labwc focus the layer surface before the popover takes its grab.
            let popup = popup.clone();
            let opening = opening.clone();
            let owner = owner.clone();
            glib::timeout_add_local_once(Duration::from_millis(50), move || {
                opening.set(false);
                if let Some(popup) = popup.upgrade()
                    && popup.parent().is_some_and(|parent| parent.is_mapped())
                {
                    popup.popup();
                } else if let Some(win) = owner.upgrade() {
                    win.set_keyboard_mode(KeyboardMode::None);
                }
            });
        }
    }
}

fn panel_icon_size(height: i32, max_size: i32) -> i32 {
    (height - 6).min(max_size)
}

fn panel_icon(height: i32, max_size: i32) -> gtk::Image {
    let image = gtk::Image::new();
    image.set_pixel_size(panel_icon_size(height, max_size));
    image.set_halign(gtk::Align::Center);
    image.set_valign(gtk::Align::Center);
    image
}

pub fn run() -> Result<(), Box<dyn Error>> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--lock-screen")) {
        use std::os::unix::process::CommandExt;
        return Err(std::process::Command::new("gtklock").exec().into());
    }
    let Some(options) = config::Options::parse()? else {
        return Ok(());
    };
    let config = Rc::new(config::Config::load(options)?);
    i18n::initialize(&config.get(i18n::GROUP, i18n::KEY, "en"));
    glib::set_prgname(Some(if config.options.settings_window {
        "labwc-panel-settings"
    } else {
        "labwc-panel-gtk4"
    }));
    gtk::init()?;
    gtk::Widget::set_default_direction(if i18n::text("text-direction") == "rtl" {
        gtk::TextDirection::Rtl
    } else {
        gtk::TextDirection::Ltr
    });
    if !gtk4_layer_shell::is_supported() {
        return Err(tr("run-the-panel-in-a-labwc-session-with-wayland").into());
    }

    let display = gdk::Display::default().ok_or(tr("no-graphical-display"))?;
    let style = gtk::CssProvider::new();
    style.load_from_data(
        r#"
        #labwc-panel { border-width: 0; padding: 0; }
        #labwc-panel button.panel-button {
            box-shadow: none; border: 0; border-radius: 0; margin: 0;
            padding: 0 6px; min-height: 0; min-width: 0;
        }
        popover.labwc-panel-popover > contents,
        popover.applications-context > contents,
        tooltip.background {
            margin-left: 6px;
            margin-right: 6px;
        }
        popover.labwc-panel-tooltip contents { padding: 5px 9px; }
        popover.applications-menu button.system-action { padding: 4px; min-width: 0; }
        popover.labwc-panel-popover .labwc-popup-heading,
        popover.labwc-panel-popover calendar > header label { font-weight: 700; }
        #labwc-panel *, #labwc-panel-settings *, tooltip, tooltip * { font-size: inherit; }
        popover.applications-menu row.drop-before { box-shadow: inset 0 2px currentColor; }
        popover.applications-menu row.drop-after { box-shadow: inset 0 -2px currentColor; }
        #labwc-panel-settings row.drop-before { box-shadow: inset 0 2px currentColor; }
        #labwc-panel-settings row.drop-after { box-shadow: inset 0 -2px currentColor; }
        #labwc-panel button.panel-square,
        #labwc-panel button.launcher,
        #labwc-panel button.system-module,
        #labwc-panel button.desktop { padding: 0; }
        #labwc-panel button.desktop { border-left: 1px solid alpha(currentColor, 0.35); }
        #labwc-panel.indicator-drop-target { box-shadow: inset 0 2px alpha(currentColor, 0.6); }
        #labwc-panel button.tray-toggle.indicator-drop-target,
        #labwc-panel .indicator-tray .indicator-drop-target {
            background: alpha(currentColor, 0.19);
        }
        #labwc-panel button.tray-toggle { padding: 0; }
        #labwc-panel popover.indicator-tray button.tray-label {
            padding: 4px 10px 4px 4px;
            border-radius: 0;
        }
        #labwc-panel popover.indicator-tray .tray-icon button.panel-button { padding: 0; }
        #labwc-panel button.battery image.error { color: @error_color; }
        #labwc-panel button.task { padding-left: 0; }
        #labwc-panel button.task-scroll-arrow { padding: 0; }
        #labwc-panel.panel-vertical button.panel-button { padding: 0; }
        #labwc-panel.panel-vertical button.desktop {
            border-left: 0;
            border-top: 1px solid alpha(currentColor, 0.35);
        }
        #labwc-panel button.launcher.insert-top,
        #labwc-panel button.task.insert-top { box-shadow: inset 0 2px currentColor; }
        #labwc-panel button.launcher.insert-bottom,
        #labwc-panel button.task.insert-bottom { box-shadow: inset 0 -2px currentColor; }
        #labwc-panel button.launcher.insert-left,
        #labwc-panel button.task.insert-left { box-shadow: inset 2px 0 currentColor; }
        #labwc-panel button.launcher.insert-right,
        #labwc-panel button.task.insert-right { box-shadow: inset -2px 0 currentColor; }
        #labwc-panel scrolledwindow { border-width: 0; }
    "#,
    );
    // GTK loads gtk.css at user priority, above these application defaults.
    gtk::style_context_add_provider_for_display(
        &display,
        &style,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    theme_studio::remember_startup_css(&style);

    for (css, priority) in [
        (include_str!("popup.css"), theme::PANEL_ROLE_PRIORITY),
        // Hover states take precedence over Theme Studio's palette preview.
        (
            include_str!("interaction.css"),
            theme::PANEL_ROLE_PRIORITY + 2,
        ),
    ] {
        let provider = gtk::CssProvider::new();
        if gtk::minor_version() >= 16 {
            provider.load_from_data(
                &css.replace(
                    "@theme_selected_bg_color",
                    "var(--accent-bg-color, @theme_selected_bg_color)",
                )
                .replace(
                    "@theme_selected_fg_color",
                    "var(--accent-fg-color, @theme_selected_fg_color)",
                ),
            );
        } else {
            provider.load_from_data(css);
        }
        gtk::style_context_add_provider_for_display(&display, &provider, priority);
    }

    if config.options.settings_window {
        return settings_process::run(config);
    }
    theme_studio::refresh_panel_accent(&config);

    let win = gtk::Window::builder()
        .title(tr("labwc-panel"))
        .decorated(false)
        .build();
    theme::restore(&config, &win);
    win.add_css_class("panel");
    win.add_css_class("labwc-surface");
    win.set_widget_name("labwc-panel");
    theme::watch_panel_variant(&win);
    theme::install_accents(&win);
    win.init_layer_shell();
    win.set_namespace(Some("labwc-panel-gtk4"));
    win.set_layer(Layer::Top);
    let height = config.height();
    let icons = config::PANEL_ICON_SIZES.map(|(key, _, default)| config.icon_size(key, default));
    win.set_keyboard_mode(KeyboardMode::None);
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    win.set_child(Some(&root));

    let keyboard = text_indicator("––", "input-keyboard-symbolic");
    let tasks = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    let task_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::External)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_width(true)
        .child(&tasks)
        .build();
    task_scroll.set_kinetic_scrolling(false);
    let width = config.task_width();
    let taskbar = windows::TaskScroll::new(&task_scroll, &tasks);
    let vertical = config.panel_edge().vertical();
    let orientation = if vertical { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal };
    taskbar.configure(orientation, if vertical { height } else { width }, height);
    let launchers = Rc::new(apps::Launchers::new(config.clone()));
    let windows = match windows::Windows::connect(
        &tasks,
        taskbar.clone(),
        &keyboard,
        width,
        height,
        icons[1],
        launchers.clone(),
    ) {
        Ok(windows) => Some(windows),
        Err(error) => {
            eprintln!(
                "{}",
                tr_format(
                    "taskbar-and-keyboard-layout",
                    &[("error", format!("{}", error))]
                )
            );
            None
        }
    };
    keyboard_menu::attach(&win, &keyboard, windows.as_ref(), config.clone());
    let desktop = popup_button(None);
    desktop.add_css_class("desktop");
    desktop.set_tooltip_text(Some(tr("show-desktop")));
    if let Some(windows) = &windows {
        let toggle = windows.clone();
        desktop.connect_clicked(move |_| toggle.borrow_mut().toggle());
        let motion = gtk::EventControllerMotion::new();
        let enter_state = windows.clone();
        let leave_state = windows.clone();
        motion.connect_enter(move |_, _, _| enter_state.borrow_mut().preview(true));
        motion.connect_leave(move |_| leave_state.borrow_mut().preview(false));
        desktop.add_controller(motion);
    } else {
        desktop.set_sensitive(false);
    }

    let panel = Rc::new(Panel {
        win: win.clone(),
        tray: tray::Tray::new(&win),
        root,
        config: config.clone(),
        launchers,
        windows,
        clipboard: Rc::new(OnceCell::new()),
        taskbar,
        keyboard,
        desktop,
        settings: RefCell::new(None),
        desktop_session: Rc::new(desktop_session::Desktop::new()),
        display_runtime: displays::Runtime::new(&display, &win, config.clone()),
        items: RefCell::new(Vec::new()),
        applied: RefCell::new(None),
    });
    let move_indicator = {
        let panel = Rc::downgrade(&panel);
        move |id: &str, in_tray| {
            panel
                .upgrade()
                .is_some_and(|panel| panel.move_indicator(id, in_tray))
        }
    };
    indicator_drag::target(&panel.tray.button, true, move_indicator.clone());
    indicator_drag::target(&panel.root, false, move_indicator);
    let weak = Rc::downgrade(&panel);
    let _ = panel.launchers.changed.set(Box::new(move || {
        if let Some(panel) = weak.upgrade() {
            panel.apply_settings(false);
        }
    }));
    let context_menu = panel.context_menu();
    let loop_ = glib::MainLoop::new(None, false);
    let display_runtime = panel.display_runtime.clone();
    win.connect_close_request(move |window| {
        window.set_visible(false);
        display_runtime.recover_panel();
        glib::Propagation::Stop
    });
    let terminate = loop_.clone();
    let signaled = glib::unix_signal_add_local(15, move || {
        terminate.quit();
        glib::ControlFlow::Continue
    });
    let interrupt = loop_.clone();
    let interrupted = glib::unix_signal_add_local(2, move || {
        interrupt.quit();
        glib::ControlFlow::Continue
    });
    panel.apply_settings(false);
    loop_.run();
    if let Some(windows) = &panel.windows {
        windows.borrow_mut().shutdown();
    }
    panel.settings.replace(None);
    context_menu.unparent();
    win.destroy();
    signaled.remove();
    interrupted.remove();
    Ok(())
}

struct PanelItem {
    key: String,
    widget: gtk::Widget,
    tray_row: Option<tray::Row>,
    placement_menu: Option<tray::PlacementMenu>,
    indicator_drag: Option<gtk::DragSource>,
    // Modules own their subscriptions; keep them alive only while in the layout.
    _module: Option<Box<dyn Any>>,
}

struct AppliedSettings {
    edge: config::PanelEdge,
    height: i32,
    task_width: i32,
    icons: [i32; 3],
    menu: menu::Appearance,
    launchers: Vec<String>,
    clock: (usize, bool),
    monitor: (usize, bool),
    battery_threshold: u8,
    theme_mode: Option<bool>,
    brightness_device: Option<String>,
    locking: desktop_session::IdleOptions,
}

struct Panel {
    win: gtk::Window,
    tray: tray::Tray,
    root: gtk::Box,
    config: Rc<config::Config>,
    launchers: Rc<apps::Launchers>,
    windows: Option<Rc<RefCell<windows::Windows>>>,
    clipboard: Rc<OnceCell<modules::clipboard::Clipboard>>,
    taskbar: Rc<windows::TaskScroll>,
    keyboard: gtk::Button,
    desktop: gtk::Button,
    settings: RefCell<Option<gio::Subprocess>>,
    desktop_session: Rc<desktop_session::Desktop>,
    display_runtime: displays::Runtime,
    items: RefCell<Vec<PanelItem>>,
    applied: RefCell<Option<AppliedSettings>>,
}

impl Panel {
    fn context_menu(self: &Rc<Self>) -> gtk::Popover {
        let popup = popover(&self.root);
        let actions = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let status = gtk::Label::new(None);
        status.set_wrap(true);
        status.set_max_width_chars(28);
        status.add_css_class("error");
        status.set_visible(false);
        let reset = status.clone();
        popup.connect_show(move |_| reset.set_visible(false));
        let weak = Rc::downgrade(self);

        for (label, shortcut) in [
            ("panel-settings", None),
            ("terminal", Some("@terminal")),
            ("browser", Some("@browser")),
        ] {
            let button = gtk::Button::with_label(tr(label));
            button.add_css_class("flat");
            if let Some(label) = button.child().and_downcast::<gtk::Label>() {
                label.set_xalign(0.0);
            }
            let popup = popup.downgrade();
            let weak = weak.clone();
            let status = status.clone();
            button.connect_clicked(move |_| {
                if let Some(id) = shortcut
                    && let Err(error) = apps::launch_shortcut(id)
                {
                    status.set_text(&error);
                    status.set_visible(true);
                    return;
                }
                if let Some(popup) = popup.upgrade() {
                    popup.popdown();
                }
                if shortcut.is_none()
                    && let Some(panel) = weak.upgrade()
                {
                    panel.open_settings();
                }
            });
            actions.append(&button);
        }
        actions.append(&status);
        popup.set_child(Some(&actions));

        let click = gesture(gdk::BUTTON_SECONDARY);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let root = self.root.downgrade();
        let anchor = popup.downgrade();
        let toggle = keyboard_popover_toggle(&self.win, &popup);
        click.connect_pressed(move |click, _, x, y| {
            let (Some(root), Some(popup)) = (root.upgrade(), anchor.upgrade()) else {
                return;
            };
            let mut hit = root.pick(x, y, gtk::PickFlags::DEFAULT);
            while let Some(widget) = hit {
                if widget.is::<gtk::Popover>()
                    || (widget.has_css_class("panel-button")
                        && !widget.has_css_class("panel-menu-button"))
                {
                    return;
                }
                hit = widget.parent();
            }
            click.set_state(gtk::EventSequenceState::Claimed);
            let window = root.root().and_downcast::<gtk::Window>();
            let has = |class| window.as_ref().is_some_and(|window| window.has_css_class(class));
            let (x, y) = if has("panel-left") {
                ((root.width() - 1).max(0), y as i32)
            } else if has("panel-right") {
                (0, y as i32)
            } else if has("panel-top") {
                (x as i32, (root.height() - 1).max(0))
            } else {
                (x as i32, 0)
            };
            popup.set_pointing_to(Some(&gdk::Rectangle::new(x, y, 1, 1)));
            toggle();
        });
        self.root.add_controller(click);
        popup
    }

    fn open_settings(self: &Rc<Self>) {
        if let Some(process) = self.settings.borrow().as_ref() {
            if self
                .windows
                .as_ref()
                .is_some_and(|windows| windows.borrow().activate_panel_settings())
            {
                return;
            }
            if settings_process::send(process, b"show\n") {
                return;
            }
        }
        let process = match settings_process::start(&self.config) {
            Ok(process) => process,
            Err(error) => {
                eprintln!(
                    "{}",
                    tr_format(
                        "could-not-open-settings",
                        &[("error", format!("{}", error))]
                    )
                );
                return;
            }
        };
        self.settings.replace(Some(process.clone()));
        let output = gio::DataInputStream::new(&process.stdout_pipe().expect("settings stdout"));
        let panel = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(Some(line)) = output.read_line_utf8_future(glib::Priority::DEFAULT).await {
                let Some(panel) = panel.upgrade() else { return };
                if let Some(preview) = line.strip_prefix("preview ") {
                    theme_studio::preview_menu_colors(preview);
                } else if line == "preview-reset" {
                    theme_studio::refresh_menu_colors(&panel.config);
                } else if line == "applied" {
                    if let Err(error) = panel.config.reload() {
                        eprintln!(
                            "{}",
                            tr_format(
                                "could-not-reload-settings",
                                &[("error", format!("{}", error))]
                            )
                        );
                        continue;
                    }
                    theme::external_settings(&panel.config);
                    theme_studio::refresh_panel_accent(&panel.config);
                    panel.apply_settings(true);
                }
            }
            if let Some(panel) = panel.upgrade() {
                let current = panel.settings.borrow().as_ref() == Some(&process);
                if current {
                    theme_studio::refresh_menu_colors(&panel.config);
                    panel.settings.replace(None);
                }
            }
        });
    }

    fn apply_settings(self: &Rc<Self>, restored: bool) {
        let locking = desktop_session::IdleOptions::read(&self.config);
        self.desktop_session.apply(locking);
        let current = AppliedSettings {
            edge: self.config.panel_edge(),
            height: self.config.height(),
            task_width: self.config.task_width(),
            icons: config::PANEL_ICON_SIZES
                .map(|(key, _, default)| self.config.icon_size(key, default)),
            menu: menu::Appearance::from_config(&self.config),
            launchers: self.config.launchers(),
            clock: (self.config.clock_format(), self.config.clock_seconds()),
            monitor: (self.config.monitor_mode(), self.config.monitor_disks()),
            battery_threshold: self.config.battery_threshold(),
            theme_mode: theme::saved_mode(&self.config),
            brightness_device: self.config.brightness_device(),
            locking,
        };
        let mut applied = self.applied.borrow_mut();
        let old = applied.as_ref();
        let height_changed = old.is_none_or(|old| old.height != current.height);
        let edge_changed = old.is_none_or(|old| old.edge != current.edge);
        let vertical = current.edge.vertical();
        let orientation = if vertical { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal };
        let menu_changed = height_changed || edge_changed || old.is_none_or(|old| old.menu != current.menu);
        let launchers_changed = height_changed || edge_changed
            || old.is_none_or(|old| {
                old.launchers != current.launchers || old.icons[0] != current.icons[0]
            });
        if edge_changed {
            use config::PanelEdge::{Bottom, Left, Right, Top};
            for (layer_edge, anchored) in [
                (Edge::Left, !vertical || current.edge == Left),
                (Edge::Right, !vertical || current.edge == Right),
                (Edge::Top, vertical || current.edge == Top),
                (Edge::Bottom, vertical || current.edge == Bottom),
            ] {
                self.win.set_anchor(layer_edge, anchored);
            }
            for edge in config::PanelEdge::ALL {
                let class = format!("panel-{}", edge.key());
                if current.edge == edge {
                    self.win.add_css_class(&class);
                } else {
                    self.win.remove_css_class(&class);
                }
            }
            if vertical {
                self.win.add_css_class("panel-vertical");
            } else {
                self.win.remove_css_class("panel-vertical");
            }
            self.root.set_orientation(orientation);
            if let Some(arrow) = self.tray.button.child().and_downcast::<gtk::Image>() {
                arrow.set_icon_name(Some(match current.edge {
                    Top => "pan-down-symbolic",
                    Bottom => "pan-up-symbolic",
                    Left => "pan-end-symbolic",
                    Right => "pan-start-symbolic",
                }));
            }
        }
        if height_changed || edge_changed {
            let thickness = current.height;
            let (width, height) = if vertical { (thickness, -1) } else { (-1, thickness) };
            self.root.set_size_request(width, height);
            self.win.set_default_size(width, height);
            self.win.set_exclusive_zone(thickness);
        }
        self.taskbar.configure(
            orientation,
            if vertical { current.height } else { current.task_width },
            current.height,
        );
        if (height_changed || edge_changed
            || old.is_none_or(|old| {
                old.task_width != current.task_width || old.icons[1] != current.icons[1]
            }))
            && let Some(windows) = &self.windows
        {
            windows
                .borrow_mut()
                .resize(current.task_width, current.height, current.icons[1]);
        }

        let mut items = self.items.borrow_mut();
        let mut available = std::mem::take(&mut *items);
        let mut seen = HashSet::new();
        for key in self.config.layout() {
            if key != "stretch" && !key.starts_with("spacer:") && !seen.insert(key.clone()) {
                continue;
            }
            let replace = (key == "menu" && menu_changed)
                || (key == "launchers" && launchers_changed)
                || (edge_changed && (key == "stretch" || key.starts_with("spacer:")))
                || (key == "clock" && old.is_none_or(|old| old.clock != current.clock))
                || (key == "memory" && old.is_none_or(|old| old.monitor != current.monitor))
                || (key == "battery"
                    && old.is_none_or(|old| old.battery_threshold != current.battery_threshold))
                || (key == "locking" && old.is_none_or(|old| old.locking != current.locking))
                || (key == "brightness"
                    && old.is_none_or(|old| old.brightness_device != current.brightness_device))
                || (key == "theme"
                    && (restored || old.is_none_or(|old| old.theme_mode != current.theme_mode)));
            let existing = available.iter().position(|item| item.key == key);
            let item = if let Some(index) = existing.filter(|_| !replace) {
                available.remove(index)
            } else if let Some(item) = self.make_item(key, &current) {
                item
            } else {
                continue;
            };
            if height_changed
                || existing.is_none()
                || replace
                || old.is_some_and(|old| old.icons[2] != current.icons[2])
            {
                Self::resize_module(&item, current.height, current.icons[2]);
            }
            items.push(item);
        }
        self.place_items(&mut items, available, &current);
        self.display_runtime.sync();
        if !seen.contains("clipboard")
            && let Some(clipboard) = self.clipboard.get()
        {
            clipboard.stop_monitoring();
        }
        *applied = Some(current);
    }

    fn place_items(&self, items: &mut [PanelItem], unused: Vec<PanelItem>, settings: &AppliedSettings) {
        let height = settings.height;
        let vertical = settings.edge.vertical();
        self.tray.popup.popdown();
        let hidden = self.config.tray_items();
        let mut tray_widgets = Vec::new();
        let mut panel_widgets = Vec::new();
        for mut item in unused {
            if let Some(menu) = item.placement_menu.take() {
                menu.remove(&item.widget);
            }
            if let Some(drag) = item.indicator_drag.take() {
                item.widget.remove_controller(&drag);
            }
            self.detach_item(&mut item);
        }
        for item in items {
            if item.placement_menu.is_some() && hidden.contains(&item.key) {
                if item.tray_row.is_none() {
                    self.detach_item(item);
                    let button = item
                        .widget
                        .downcast_ref::<gtk::Button>()
                        .expect("indicator button");
                    let name = config::TRAY_INDICATORS
                        .iter()
                        .find_map(|(id, name)| (*id == item.key).then_some(*name))
                        .expect("indicator name");
                    button.remove_css_class("panel-square");
                    let row = self.tray.row(button, &item.key, tr(name));
                    if let Some(menu) = &item.placement_menu {
                        menu.attach_to_row(&row.widget);
                    }
                    item.tray_row = Some(row);
                }
                let row = item.tray_row.as_ref().expect("indicator row");
                row.resize(height);
                row.show_value(self.config.show_indicator_value(&item.key));
                tray_widgets.push(row.widget.clone().upcast());
            } else {
                if item.tray_row.is_some() {
                    self.detach_item(item);
                }
                if let Some(button) = item.widget.downcast_ref::<gtk::Button>() {
                    let square = vertical || match item.key.as_str() {
                        "clock" => false,
                        "memory" => settings.monitor.0 == 2,
                        "menu" => self.config.menu_button_mode() == 1,
                        _ => true,
                    };
                    if square {
                        button.add_css_class("panel-square");
                    } else {
                        button.remove_css_class("panel-square");
                    }
                    button.set_size_request(if square { height } else { -1 }, height);
                    match item.key.as_str() {
                        "clock" => {
                            let (icon, label) = text_indicator_parts(button);
                            icon.set_visible(vertical);
                            label.set_visible(!vertical);
                        }
                        "keyboard" => {
                            let (_, label) = text_indicator_parts(button);
                            label.set_max_width_chars(if vertical { 3 } else { -1 });
                            label.set_ellipsize(if vertical {
                                gtk::pango::EllipsizeMode::End
                            } else {
                                gtk::pango::EllipsizeMode::None
                            });
                        }
                        "memory" => {
                            if let Some(label) = button.child().and_then(|row| row.last_child()).and_downcast::<gtk::Label>() {
                                label.set_visible(!vertical && settings.monitor.0 != 2);
                            }
                        }
                        _ => {}
                    }
                }
                panel_widgets.push(item.widget.clone());
            }
        }

        self.tray.button.set_visible(!tray_widgets.is_empty());
        Self::order_widgets(&self.root, panel_widgets.iter());
        Self::order_widgets(&self.tray.rows, tray_widgets.iter());
    }

    fn move_indicator(self: &Rc<Self>, id: &str, in_tray: bool) -> bool {
        if !self
            .items
            .borrow()
            .iter()
            .any(|item| item.key == id && item.placement_menu.is_some())
        {
            return false;
        }
        let mut hidden = self.config.tray_items();
        config::set_tray_placement(&mut hidden, id, in_tray);
        if let Err(error) = self.config.update(|candidate| {
            candidate
                .keys
                .set_string("tray", "items", &hidden.join(", "));
        }) {
            eprintln!(
                "{}",
                tr_format(
                    "could-not-move-the-indicator",
                    &[("error", format!("{}", error))]
                )
            );
            return false;
        }
        if let Some(settings) = self.settings.borrow().as_ref() {
            settings_process::send(settings, b"sync\n");
        }
        let panel = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(panel) = panel.upgrade() {
                panel.apply_settings(false);
            }
        });
        true
    }

    fn move_launcher(&self, source: usize, next: usize) -> bool {
        let previous = self.config.launchers();
        if source >= previous.len() || next >= previous.len() {
            return false;
        }
        let mut order = previous.clone();
        let id = order.remove(source);
        order.insert(next, id);
        if let Err(error) = self.config.update(|candidate| {
            candidate
                .keys
                .set_string("launchers", "items", &order.join(", "));
        }) {
            eprintln!(
                "{}",
                tr_format(
                    "could-not-reorder-shortcuts",
                    &[("error", format!("{}", error))]
                )
            );
            return false;
        }
        if let Some(current) = self.applied.borrow_mut().as_mut() {
            current.launchers = order;
        }
        if let Some(settings) = self.settings.borrow().as_ref() {
            settings_process::send(settings, b"sync\n");
        }
        true
    }

    fn detach_item(&self, item: &mut PanelItem) {
        if let Some(row) = item.tray_row.take() {
            self.tray.remove_row(row);
        } else if item.widget.parent().is_some() {
            self.root.remove(&item.widget);
        }
    }

    fn order_widgets<'a>(container: &gtk::Box, widgets: impl Iterator<Item = &'a gtk::Widget>) {
        let mut previous = None;
        for widget in widgets {
            if widget.parent().is_none() {
                container.insert_child_after(widget, previous);
            } else if widget.prev_sibling().as_ref() != previous {
                container.reorder_child_after(widget, previous);
            }
            previous = Some(widget);
        }
    }

    fn resize_module(item: &PanelItem, height: i32, icon_size: i32) {
        if matches!(item.key.as_str(), "clock" | "keyboard") {
            let button = item
                .widget
                .downcast_ref::<gtk::Button>()
                .expect("text indicator button");
            text_indicator_parts(button)
                .0
                .set_pixel_size(panel_icon_size(height, icon_size));
        } else if item.key == "memory" {
            if let Some(icon) = item
                .widget
                .downcast_ref::<gtk::Button>()
                .and_then(gtk::Button::child)
                .and_then(|box_| box_.first_child())
                .and_downcast::<gtk::DrawingArea>()
            {
                let size = panel_icon_size(height, icon_size);
                icon.set_content_width(size);
                icon.set_content_height(size);
            }
        } else if item.widget.has_css_class("system-module")
            && let Some(icon) = item
                .widget
                .downcast_ref::<gtk::Button>()
                .and_then(gtk::Button::child)
                .and_downcast::<gtk::Image>()
        {
            icon.set_pixel_size(panel_icon_size(height, icon_size));
        }
    }

    fn make_item(self: &Rc<Self>, key: String, settings: &AppliedSettings) -> Option<PanelItem> {
        fn module<T: 'static>(
            (button, module): (gtk::Button, Rc<T>),
        ) -> (gtk::Widget, Option<Box<dyn Any>>) {
            (button.upcast(), Some(Box::new(module)))
        }
        let height = settings.height;
        let vertical = settings.edge.vertical();
        let orientation = self.root.orientation();
        let (widget, owner) = match key.as_str() {
            "menu" => {
                let weak = Rc::downgrade(self);
                let button = menu::button(
                    &self.win,
                    self.config.clone(),
                    self.launchers.clone(),
                    move || {
                        if let Some(panel) = weak.upgrade() {
                            panel.open_settings();
                        }
                    },
                );
                button.add_css_class("panel-menu-button");
                (button.upcast(), None)
            }
            "tasks" => (self.taskbar.widget.clone().upcast(), None),
            "keyboard" => (self.keyboard.clone().upcast(), None),
            "desktop" => (self.desktop.clone().upcast(), None),
            "memory" => (
                modules::monitor::start(&self.win, height, settings.monitor).upcast(),
                None,
            ),
            "clock" => (clock(&self.win, settings.clock).upcast(), None),
            "tray" => (self.tray.button.clone().upcast(), None),
            "theme" => {
                let weak = Rc::downgrade(self);
                let button = theme::button(height, self.config.clone(), move |dark| {
                    if let Some(panel) = weak.upgrade()
                        && let Some(applied) = panel.applied.borrow_mut().as_mut()
                    {
                        applied.theme_mode = Some(dark);
                    }
                });
                (button.upcast(), None)
            }
            "screenshot" => (
                modules::screenshot::start(
                    &self.win,
                    height,
                    self.config.clone(),
                    self.clipboard.clone(),
                )
                .upcast(),
                None,
            ),
            "displays" => (displays::indicator(&self.win, height).upcast(), None),
            "notifications" => (
                modules::notifications::start(&self.win, height).upcast(),
                None,
            ),
            "clipboard" => {
                let clipboard = self
                    .clipboard
                    .get_or_init(|| modules::clipboard::Clipboard::connect(true));
                (
                    modules::clipboard::button_for(&self.win, height, clipboard).upcast(),
                    None,
                )
            }
            "locking" => (
                desktop_session::indicator(&self.win, height, settings.locking, &self.desktop_session)
                    .upcast(),
                None,
            ),
            "wifi" => module(modules::wifi::start(&self.win, height)),
            "bluetooth" => module(modules::bluetooth::start(&self.win, height)),
            "volume" => module(modules::volume::start(&self.win, height)),
            "brightness" => module(modules::brightness::start(
                &self.win,
                height,
                settings.brightness_device.clone(),
            )),
            "battery" => module(modules::battery::start(
                &self.win,
                height,
                settings.battery_threshold,
            )),
            "launchers" => {
                let group = gtk::Box::new(orientation, 0);
                let weak = Rc::downgrade(self);
                let drag = task_drag::TaskDrag::attach(&group, None, move |source, next| {
                    weak.upgrade()
                        .is_some_and(|panel| panel.move_launcher(source, next))
                });
                for app in &settings.launchers {
                    let button = apps::launcher(
                        &self.win,
                        app,
                        height,
                        settings.icons[0],
                        self.launchers.clone(),
                        self.windows.as_ref(),
                    );
                    drag.bind(&button, || {});
                    group.append(&button);
                }
                (group.upcast(), Some(Box::new(drag) as Box<dyn Any>))
            }
            "stretch" => {
                let stretch = gtk::Box::new(orientation, 0);
                stretch.set_hexpand(!vertical);
                stretch.set_vexpand(vertical);
                (stretch.upcast(), None)
            }
            value => {
                let width = value.strip_prefix("spacer:")?.parse::<i32>().ok()?;
                let spacer = gtk::Box::new(orientation, 0);
                let length = width.clamp(0, 512);
                let (width, height) = if vertical { (-1, length) } else { (length, -1) };
                spacer.set_size_request(width, height);
                (spacer.upcast(), None)
            }
        };
        let placement_menu = config::is_indicator(&key).then(|| {
            widget.add_css_class("panel-indicator");
            let button = widget
                .downcast_ref::<gtk::Button>()
                .expect("indicator button");
            let weak = Rc::downgrade(self);
            let indicator = key.clone();
            tray::PlacementMenu::new(button, &self.win, move |in_tray| {
                if let Some(panel) = weak.upgrade() {
                    panel.move_indicator(&indicator, in_tray);
                }
            })
        });
        let indicator_drag = placement_menu
            .as_ref()
            .map(|_| indicator_drag::source(&widget, &key, &self.tray));
        Some(PanelItem {
            key,
            widget,
            tray_row: None,
            placement_menu,
            indicator_drag,
            _module: owner,
        })
    }
}

fn clock(window: &gtk::Window, (format, seconds): (usize, bool)) -> gtk::Button {
    let button = text_indicator("", "preferences-system-time-symbolic");
    let popup = popover(&button);
    suppress_tooltip(&button, &popup);
    let calendar = gtk::Calendar::new();
    let current = |calendar: &gtk::Calendar| {
        if let Ok(today) = glib::DateTime::now_local() {
            calendar.select_day(&today);
        }
    };
    let today = gtk::Button::with_label(tr("today"));
    let cal = calendar.clone();
    today.connect_clicked(move |_| current(&cal));
    let content = gtk::Box::new(gtk::Orientation::Vertical, 3);
    content.append(&calendar);
    content.append(&today);
    popup.set_child(Some(&content));
    let calendar_popup = popup.downgrade();
    let toggle = keyboard_popover_toggle(window, &popup);
    button.connect_clicked(move |_| {
        if !calendar_popup
            .upgrade()
            .is_some_and(|popup| popup.is_visible())
        {
            current(&calendar);
        }
        toggle();
    });
    let calendar_popup = popup.downgrade();
    let clock_text = text_indicator_parts(&button).1.downgrade();
    let update = move |button: &gtk::Button| {
        let now = Local::now();
        let days = [
            tr("mon"),
            tr("tue"),
            tr("wed"),
            tr("thu"),
            tr("fri"),
            tr("sat"),
            tr("sun"),
        ];
        let months = [
            tr("jan"),
            tr("feb"),
            tr("mar"),
            tr("apr"),
            tr("may"),
            tr("jun"),
            tr("jul"),
            tr("aug"),
            tr("sep"),
            tr("oct"),
            tr("nov"),
            tr("dec"),
        ];
        let date = tr_format(
            "short-date",
            &[
                (
                    "weekday",
                    days[now.weekday().num_days_from_monday() as usize].to_owned(),
                ),
                ("day", format!("{:02}", now.day())),
                ("month", months[now.month0() as usize].to_owned()),
            ],
        );
        let time = now.format(if seconds { "%H:%M:%S" } else { "%H:%M" });
        let label = match format {
            1 => time.to_string(),
            2 => format!("{} {time}", now.format("%d.%m.%Y")),
            3 => date,
            _ => format!("{date} {time}"),
        };
        if let Some(clock_text) = clock_text.upgrade()
            && clock_text.text() != label
        {
            clock_text.set_text(&label);
        }
        let tooltip = format!(
            "{} {} {}",
            now.day(),
            months[now.month0() as usize],
            now.year()
        );
        if button.tooltip_text().as_deref() != Some(tooltip.as_str()) {
            button.set_tooltip_text(Some(&tooltip));
            button.set_has_tooltip(
                !calendar_popup
                    .upgrade()
                    .is_some_and(|popup| popup.is_visible()),
            );
        }
    };
    update(&button);
    let button_ref = button.downgrade();
    glib::timeout_add_local(
        Duration::from_secs(if seconds && format != 3 { 1 } else { 2 }),
        move || {
            let Some(button) = button_ref.upgrade() else {
                return glib::ControlFlow::Break;
            };
            update(&button);
            glib::ControlFlow::Continue
        },
    );
    button
}
