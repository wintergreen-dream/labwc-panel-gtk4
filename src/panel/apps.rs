use crate::panel::i18n::{message as tr_format, text as tr};
use gtk::{gdk, gio, glib, prelude::*};
use std::{
    cell::{OnceCell, RefCell},
    process::Command,
    rc::Rc,
};

use super::{config::Config, windows::Windows};

pub fn entries() -> Vec<gio::DesktopAppInfo> {
    let mut apps: Vec<_> = gio::AppInfo::all()
        .into_iter()
        .filter_map(|app| app.downcast::<gio::DesktopAppInfo>().ok())
        .filter(|app| app.should_show())
        .collect();
    apps.sort_by_cached_key(|app| app.display_name().to_lowercase());
    apps
}

pub fn resolve(id: &str) -> Option<gio::DesktopAppInfo> {
    if id.is_empty() {
        return None;
    }
    let desktop = if id.ends_with(".desktop") {
        id.to_owned()
    } else {
        format!("{id}.desktop")
    };
    gio::DesktopAppInfo::new(&desktop).or_else(|| {
        entries().into_iter().find(|app| {
            app.id()
                .is_some_and(|app_id| app_id.eq_ignore_ascii_case(&desktop))
                || app
                    .startup_wm_class()
                    .is_some_and(|class| class.eq_ignore_ascii_case(id))
                || app
                    .executable()
                    .file_name()
                    .is_some_and(|exe| exe.eq_ignore_ascii_case(id))
        })
    })
}

fn default_for(id: &str) -> Option<gio::AppInfo> {
    match id {
        "@files" => gio::AppInfo::default_for_type("inode/directory", false),
        "@browser" => gio::AppInfo::default_for_uri_scheme("https"),
        "@terminal" => terminal_program().and_then(resolve).map(|app| app.upcast()),
        _ => resolve(id).map(|app| app.upcast()),
    }
}

pub fn run_command(program: &str, args: &[&str]) -> Result<(), String> {
    let mut process = Command::new(program)
        .args(args)
        .spawn()
        .map_err(|error| format!("{program}: {error}"))?;
    std::thread::spawn(move || {
        let _ = process.wait();
    });
    Ok(())
}

pub fn launch(app: &gio::AppInfo, args: &[gio::File]) -> Result<(), String> {
    let context = gdk::Display::default().map(|display| display.app_launch_context());
    app.launch(args, context.as_ref())
        .map_err(|error| error.to_string())
}

pub struct Launchers {
    config: Rc<Config>,
    pub changed: OnceCell<Box<dyn Fn()>>,
}

impl Launchers {
    pub fn new(config: Rc<Config>) -> Self {
        Self {
            config,
            changed: OnceCell::new(),
        }
    }

    pub fn action(&self, id: &str) -> (&'static str, bool) {
        if self
            .config
            .launchers()
            .iter()
            .any(|entry| same_launcher(entry, id))
        {
            (tr("unpin-from-panel"), false)
        } else {
            (tr("pin-to-panel"), true)
        }
    }

    pub fn set(&self, id: &str, pinned: bool) -> Result<(), Box<dyn std::error::Error>> {
        let mut items = self.config.launchers();
        if pinned {
            if !items.iter().any(|entry| same_launcher(entry, id)) {
                items.push(id.to_owned());
            }
        } else {
            items.retain(|entry| !same_launcher(entry, id));
        }
        self.config.update(|candidate| {
            candidate
                .keys
                .set_string("launchers", "items", &items.join(", "));
            let mut layout = candidate.layout();
            if pinned && !layout.iter().any(|item| item == "launchers") {
                let position = layout
                    .iter()
                    .position(|item| item == "menu")
                    .map(|index| index + 1)
                    .or_else(|| layout.iter().position(|item| item == "tasks"))
                    .unwrap_or(0);
                layout.insert(position, "launchers".to_owned());
                candidate
                    .keys
                    .set_string("panel", "layout", &layout.join(", "));
            }
        })?;
        if let Some(changed) = self.changed.get() {
            changed();
        }
        Ok(())
    }

    pub fn set_from_button(&self, button: &gtk::Button, id: &str, pinned: bool) {
        if let Err(error) = self.set(id, pinned) {
            let parent = button.root().and_downcast::<gtk::Window>();
            gtk::AlertDialog::builder()
                .message(tr("could-not-save-panel-shortcuts"))
                .detail(error.to_string())
                .build()
                .show(parent.as_ref());
        }
    }
}

fn same_launcher(entry: &str, id: &str) -> bool {
    entry == id
        || (!entry.starts_with('@')
            && !entry.ends_with(".desktop")
            && resolve(entry).and_then(|app| app.id()).as_deref() == Some(id))
}

pub fn launcher(
    win: &gtk::Window,
    id: &str,
    height: i32,
    icon_size: i32,
    launchers: Rc<Launchers>,
    windows: Option<&Rc<RefCell<Windows>>>,
) -> gtk::Button {
    let button = super::popup_button(None);
    button.add_css_class("launcher");
    button.set_size_request(height, height);
    let image = super::panel_icon(height, icon_size);
    let (name, icon) = shortcut_details(id);
    image.set_from_gicon(&icon);
    button.set_child(Some(&image));
    button.set_tooltip_text(Some(&name));
    let popup = super::popover(&button);
    super::suppress_tooltip(&button, &popup);
    let unpin = gtk::Button::with_label(tr("unpin-from-panel"));
    let launch = gtk::Button::with_label(tr("launch"));
    let actions = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let application_actions = gtk::Box::new(gtk::Orientation::Vertical, 4);
    for item in [&launch, &unpin] {
        item.add_css_class("flat");
    }
    actions.append(&launch);
    actions.append(&application_actions);
    actions.append(&unpin);
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .max_content_height(300)
        .propagate_natural_width(true)
        .propagate_natural_height(true)
        .child(&actions)
        .build();
    popup.set_child(Some(&scroll));
    let click = super::gesture(3);
    let menu = popup.downgrade();
    let shortcut = id.to_owned();
    click.connect_pressed(move |_, _, _, _| {
        if let Some(menu) = menu.upgrade() {
            if menu.is_visible() {
                menu.popdown();
            } else {
                while let Some(child) = application_actions.first_child() {
                    application_actions.remove(&child);
                }
                let popup = menu.downgrade();
                append_desktop_actions(&application_actions, &shortcut, move || {
                    if let Some(popup) = popup.upgrade() {
                        popup.popdown();
                    }
                });
                menu.popup();
            }
        }
    });
    button.add_controller(click);
    let opening = id.to_owned();
    let owner = button.downgrade();
    let menu = popup.downgrade();
    let caption = name.clone();
    launch.connect_clicked(move |_| {
        if let Some(menu) = menu.upgrade() {
            menu.popdown();
        }
        if let Some(owner) = owner.upgrade() {
            launch_from_button(&owner, &opening, &caption);
        }
    });
    let owner = button.downgrade();
    let menu = popup.downgrade();
    let pin_id = id.to_owned();
    unpin.connect_clicked(move |_| {
        if let Some(menu) = menu.upgrade() {
            menu.popdown();
        }
        if let Some(owner) = owner.upgrade() {
            launchers.set_from_button(&owner, &pin_id, false);
        }
    });

    let picker = super::popover(&button);
    super::suppress_tooltip(&button, &picker);
    let body = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .min_content_width(220)
        .max_content_height(300)
        .propagate_natural_width(true)
        .propagate_natural_height(true)
        .child(&body)
        .build();
    picker.set_child(Some(&scroll));
    let picker_ref = picker.downgrade();
    let toggle = super::keyboard_popover_toggle(win, &picker);
    let windows = windows.map(Rc::downgrade);
    let id = id.to_owned();
    button.connect_clicked(move |button| {
        let Some(picker) = picker_ref.upgrade() else {
            return;
        };
        if picker.is_visible() {
            picker.popdown();
            return;
        }
        let Some((windows, matches)) = windows.as_ref().and_then(|weak| {
            let windows = weak.upgrade()?;
            let app = default_for(&id)?.id()?;
            let matches = windows.borrow().matching(&app);
            Some((windows, matches))
        }) else {
            launch_from_button(button, &id, &name);
            return;
        };
        match matches.as_slice() {
            [] => launch_from_button(button, &id, &name),
            [(handle, _, _)] => windows.borrow().activate(handle),
            _ => {
                while let Some(child) = body.first_child() {
                    body.remove(&child);
                }
                for (handle, title, active) in matches {
                    let item = gtk::Button::new();
                    let label = gtk::Label::new(Some(&title));
                    label.set_max_width_chars(38);
                    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
                    label.set_xalign(0.0);
                    item.set_child(Some(&label));
                    item.set_tooltip_text(Some(&title));
                    if active {
                        item.add_css_class("suggested-action");
                    } else {
                        item.add_css_class("flat");
                    }
                    let popup = picker.downgrade();
                    let windows = Rc::downgrade(&windows);
                    item.connect_clicked(move |_| {
                        if let Some(popup) = popup.upgrade() {
                            popup.popdown();
                        }
                        if let Some(windows) = windows.upgrade() {
                            windows.borrow().activate(&handle);
                        }
                    });
                    body.append(&item);
                }
                toggle();
            }
        }
    });
    button
}

pub fn append_desktop_actions(box_: &gtk::Box, id: &str, close: impl Fn() + Clone + 'static) {
    let Some(app) = default_for(id).and_downcast::<gio::DesktopAppInfo>() else {
        return;
    };
    for action in app.list_actions() {
        let label = gtk::Label::new(Some(&app.action_name(&action)));
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        label.set_max_width_chars(34);
        let item = gtk::Button::new();
        item.add_css_class("flat");
        item.set_child(Some(&label));
        let app = app.clone();
        let close = close.clone();
        item.connect_clicked(move |item| {
            let context = item.display().app_launch_context();
            close();
            app.launch_action(&action, Some(&context));
        });
        box_.append(&item);
    }
}

fn launch_from_button(button: &gtk::Button, id: &str, name: &str) {
    if let Err(error) = launch_shortcut(id) {
        eprintln!("{error}");
        button.set_tooltip_text(Some(&error));
    } else {
        button.set_tooltip_text(Some(name));
    }
}

pub fn shortcut_details(id: &str) -> (String, gio::Icon) {
    let app = default_for(id);
    let (name, fallback) = match id {
        "@files" => (tr("files").into(), "system-file-manager"),
        "@browser" => (tr("browser").into(), "web-browser"),
        "@terminal" => (tr("terminal").into(), "utilities-terminal"),
        _ => (
            app.as_ref()
                .map_or_else(|| id.into(), |app| app.display_name().into()),
            "application-x-executable",
        ),
    };
    let icon = app
        .and_then(|app| app.icon())
        .unwrap_or_else(|| gio::ThemedIcon::new(fallback).upcast());
    (name, icon)
}

fn terminal_program() -> Option<&'static str> {
    [
        "xdg-terminal-exec",
        "lab-sensible-terminal",
        "xfce4-terminal",
        "foot",
        "kgx",
        "gnome-terminal",
        "alacritty",
        "konsole",
        "xterm",
    ]
    .into_iter()
    .find(|exe| glib::find_program_in_path(exe).is_some())
}

pub fn launch_shortcut(id: &str) -> Result<(), String> {
    if id == "@terminal" {
        terminal_program()
            .ok_or_else(|| tr("terminal-not-found").into())
            .and_then(|exe| run_command(exe, &[]))
    } else if id == "@browser" {
        default_for(id)
            .ok_or_else(|| tr("browser-not-found").into())
            .and_then(|app| launch(&app, &[]))
            .or_else(|error| run_command("xdg-open", &["about:blank"]).map_err(|_| error))
    } else if id == "@files" {
        default_for(id)
            .ok_or_else(|| tr("file-manager-not-found").into())
            .and_then(|app| launch(&app, &[gio::File::for_path(glib::home_dir())]))
    } else {
        default_for(id)
            .ok_or_else(|| tr_format("application-not-found", &[("id", format!("{}", id))]))
            .and_then(|app| launch(&app, &[]))
    }
}
