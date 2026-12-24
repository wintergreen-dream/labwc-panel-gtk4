use super::{
    apps,
    config::{self, Config},
    desktop_session,
};
use crate::panel::i18n::{message as tr_format, text as tr};
use gtk::{gdk, gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    path::Path,
    rc::Rc,
};

const CATEGORIES: &[(&str, &str, &str)] = &[
    ("Utility", "accessories", "applications-utilities-symbolic"),
    (
        "Development",
        "development",
        "applications-development-symbolic",
    ),
    ("Education", "education", "applications-science-symbolic"),
    ("Game", "games", "applications-games-symbolic"),
    ("Graphics", "graphics", "applications-graphics-symbolic"),
    ("Network", "internet", "applications-internet-symbolic"),
    (
        "AudioVideo",
        "multimedia",
        "applications-multimedia-symbolic",
    ),
    ("Office", "office", "x-office-document-symbolic"),
    ("Science", "science", "applications-science-symbolic"),
    ("Settings", "settings", "preferences-system-symbolic"),
    ("System", "system", "applications-system-symbolic"),
    ("Other", "other", "application-x-executable-symbolic"),
];
const ALL_APPS: usize = CATEGORIES.len();

struct Application {
    id: String,
    app: gio::DesktopAppInfo,
    terms: String,
    categories: Vec<usize>,
}

impl Application {
    fn new(app: gio::DesktopAppInfo) -> Option<Self> {
        let id = app.id()?.to_string();
        let terms = format!(
            "{} {} {} {}",
            app.display_name(),
            app.description().unwrap_or_default(),
            app.keywords().join(" "),
            id,
        )
        .to_lowercase();
        let tags = app.categories().unwrap_or_default();
        let mut categories = tags
            .split(';')
            .filter_map(|tag| {
                let tag = match tag {
                    "Audio" | "Video" => "AudioVideo",
                    tag => tag,
                };
                CATEGORIES.iter().position(|(key, _, _)| *key == tag)
            })
            .collect::<Vec<_>>();
        if categories.is_empty() {
            categories.push(CATEGORIES.len() - 1);
        }
        Some(Self {
            id,
            app,
            terms,
            categories,
        })
    }
}

#[derive(Clone, Copy)]
enum Page {
    Home,
    Categories,
    Category(usize),
}

#[derive(Clone)]
enum Item {
    Shortcut(String),
    Application(usize),
    Category(usize),
}

fn category_icon(symbolic: &str, colorful: bool) -> gio::Icon {
    if !colorful {
        return gio::ThemedIcon::new(symbolic).upcast();
    }
    let regular = symbolic.trim_end_matches("-symbolic");
    let alternates: &[&str] = match regular {
        "view-grid" => &["view-grid", "view-app-grid", "applications-other"],
        "x-office-document" => &["applications-office", "x-office-document"],
        _ => std::slice::from_ref(&regular),
    };
    let mut names = alternates.to_vec();
    names.push(symbolic);
    gio::ThemedIcon::from_names(&names).upcast()
}

struct Menu {
    config: Rc<Config>,
    launchers: Rc<apps::Launchers>,
    popup: glib::WeakRef<gtk::Popover>,
    search: gtk::SearchEntry,
    list: gtk::ListBox,
    scroll: gtk::ScrolledWindow,
    navigation: gtk::Button,
    navigation_text: gtk::Label,
    navigation_icon: gtk::Image,
    status: gtk::Label,
    page: Cell<Page>,
    applications: RefCell<Vec<Application>>,
    applications_dirty: Cell<bool>,
    applications_monitor: gio::AppInfoMonitor,
    applications_changed: Cell<Option<glib::SignalHandlerId>>,
    rows: RefCell<Vec<Item>>,
    context: RefCell<Option<gtk::Popover>>,
    pinned_icon_size: i32,
    app_icon_size: i32,
    colorful_categories: bool,
}

#[derive(PartialEq, Eq)]
pub struct Appearance {
    sizes: [i32; 7],
    colorful_categories: bool,
    mode: usize,
    text: String,
    icon: String,
    places: Vec<String>,
    custom_places: Vec<config::CustomPlace>,
    actions: Vec<String>,
}

impl Appearance {
    pub fn from_config(config: &Config) -> Self {
        let custom_places = config.custom_places();
        Self {
            sizes: [
                config::MENU_WIDTH,
                config::MENU_HEIGHT,
                config::PINNED_ICON_SIZE,
                config::APP_ICON_SIZE,
                config::SHORTCUT_ICON_SIZE,
                config::ACTION_ICON_SIZE,
                config::MENU_BUTTON_ICON_SIZE,
            ]
            .map(|spec| config.menu_number(spec)),
            colorful_categories: config.colorful_category_icons(),
            mode: config.menu_button_mode(),
            text: config.custom_menu_label(),
            icon: config.get(config::MENU_BUTTON_GROUP, "icon", config::MENU_ICON),
            places: config.menu_places(&custom_places),
            custom_places,
            actions: config.menu_choices("actions", config::MENU_ACTIONS),
        }
    }
}

pub fn button(
    win: &gtk::Window,
    config: Rc<Config>,
    launchers: Rc<apps::Launchers>,
    open_settings: impl Fn() + 'static,
) -> gtk::Button {
    let label = config.custom_menu_label();
    let label = if label.trim().is_empty() {
        tr("menu")
    } else {
        label.trim()
    };
    let mode = if win.has_css_class("panel-vertical") { 1 } else { config.menu_button_mode() };
    let button = super::popup_button((mode == 0).then_some(label));
    button.add_css_class("applications-button");
    button.set_tooltip_text(Some(label));
    button.update_property(&[gtk::accessible::Property::Label(label)]);
    if mode != 0 {
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        content.set_halign(gtk::Align::Center);
        content.set_valign(gtk::Align::Center);
        let image = menu_button_image(
            &button,
            &config.get(config::MENU_BUTTON_GROUP, "icon", config::MENU_ICON),
            config
                .menu_number(config::MENU_BUTTON_ICON_SIZE)
                .min(config.height() - 6),
        );
        content.append(&image);
        if mode == 2 {
            content.append(&gtk::Label::new(Some(label)));
        }
        button.set_child(Some(&content));
    }
    let popup = super::popover(&button);
    super::suppress_tooltip(&button, &popup);
    popup.add_css_class("applications-menu");

    let root = gtk::Grid::builder().column_homogeneous(true).build();
    // Adwaita's popover border, padding and the margins below use 30 logical pixels.
    let content_width = config.menu_number(config::MENU_WIDTH) - 30;
    root.set_size_request(content_width, config.menu_number(config::MENU_HEIGHT) - 30);
    root.set_margin_top(6);
    root.set_margin_bottom(6);
    root.set_margin_start(6);
    root.set_margin_end(6);

    let left = gtk::Box::new(gtk::Orientation::Vertical, 8);
    left.add_css_class("applications-left");
    let applications = gtk::Box::new(gtk::Orientation::Vertical, 8);
    applications.set_margin_end(8);
    applications.set_vexpand(true);
    left.append(&applications);
    let navigation = gtk::Button::new();
    navigation.add_css_class("flat");
    navigation.add_css_class("applications-action");
    navigation.set_hexpand(true);
    navigation.set_halign(gtk::Align::Fill);
    let navigation_box = gtk::Box::new(gtk::Orientation::Horizontal, 7);
    let navigation_text = gtk::Label::new(Some(tr("all-applications")));
    navigation_text.set_hexpand(true);
    navigation_text.set_xalign(0.0);
    navigation_text.set_ellipsize(gtk::pango::EllipsizeMode::End);
    let navigation_icon = small_icon("go-next-symbolic");
    navigation_box.append(&navigation_text);
    navigation_box.append(&navigation_icon);
    navigation.set_child(Some(&navigation_box));

    let list = gtk::ListBox::new();
    list.add_css_class("navigation-sidebar");
    list.set_activate_on_single_click(true);
    let scroll = scrolled(&list);
    applications.append(&scroll);
    applications.append(&navigation);

    let search = gtk::SearchEntry::new();
    search.add_css_class("applications-search");
    search.set_placeholder_text(Some(tr("find-an-application")));
    search.set_hexpand(true);
    search.set_width_chars(1);
    applications.append(&search);
    let status = gtk::Label::new(None);
    status.set_wrap(true);
    status.set_visible(false);
    status.add_css_class("error");
    applications.append(&status);

    let places = gtk::Box::new(gtk::Orientation::Vertical, 8);
    places.add_css_class("applications-right");
    places.set_margin_start(8);
    places.set_hexpand(true);
    let action_status = gtk::Label::new(None);
    action_status.set_wrap(true);
    action_status.set_visible(false);
    action_status.add_css_class("error");
    let reset = action_status.clone();
    popup.connect_show(move |_| reset.set_visible(false));
    places.append(&shortcuts(
        &popup,
        config.clone(),
        &action_status,
        config.menu_number(config::SHORTCUT_ICON_SIZE),
        open_settings,
    ));
    places.append(&action_status);
    places.append(&system_actions(
        win,
        &popup,
        &action_status,
        &config,
        config.menu_number(config::ACTION_ICON_SIZE),
        content_width * 2 / 5,
    ));

    // Five homogeneous columns provide a stable 3:2 split at any menu width.
    root.attach(&left, 0, 0, 3, 1);
    root.attach(&places, 3, 0, 2, 1);
    popup.set_child(Some(&root));

    let menu = Rc::new(Menu {
        pinned_icon_size: config.menu_number(config::PINNED_ICON_SIZE),
        app_icon_size: config.menu_number(config::APP_ICON_SIZE),
        colorful_categories: config.colorful_category_icons(),
        config,
        launchers,
        popup: popup.downgrade(),
        search,
        list,
        scroll,
        navigation,
        navigation_text,
        navigation_icon,
        status,
        page: Cell::new(Page::Home),
        applications: RefCell::new(Vec::new()),
        applications_dirty: Cell::new(true),
        applications_monitor: gio::AppInfoMonitor::get(),
        applications_changed: Cell::new(None),
        rows: RefCell::new(Vec::new()),
        context: RefCell::new(None),
    });
    menu.connect(&popup);
    let weak = Rc::downgrade(&menu);
    super::menu_drag::attach(&menu.list, move |from, next| {
        weak.upgrade().is_some_and(|menu| menu.move_pin(from, next))
    });
    let toggle = super::keyboard_popover_toggle(win, &popup);
    button.connect_clicked(move |_| toggle());
    button
}

fn scrolled(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::External)
        .vexpand(true)
        .child(child)
        .build()
}

fn menu_button_image(widget: &gtk::Button, name: &str, size: i32) -> gtk::Image {
    let name = name.trim();
    let path = Path::new(name);
    let theme = gtk::IconTheme::for_display(&widget.display());
    let image = if path.is_absolute() && path.is_file() {
        gtk::Image::from_gicon(&gio::FileIcon::new(&gio::File::for_path(path)))
    } else {
        let icon = if !name.is_empty() && theme.has_icon(name) {
            name
        } else {
            config::MENU_ICON
        };
        gtk::Image::from_icon_name(icon)
    };
    image.set_pixel_size(size);
    image
}

fn small_icon(icon: &str) -> gtk::Image {
    let image = gtk::Image::from_icon_name(icon);
    image.set_pixel_size(16);
    image
}

fn icon_button(icon: &str, text: &str, size: i32) -> gtk::Button {
    let button = gtk::Button::new();
    let image = gtk::Image::from_icon_name(icon);
    image.set_pixel_size(size);
    button.set_child(Some(&image));
    button.add_css_class("flat");
    button.add_css_class("applications-action");
    button.set_tooltip_text(Some(text));
    button.update_property(&[gtk::accessible::Property::Label(text)]);
    button
}

fn label_with_icon(name: &str, icon: &gio::Icon, size: i32) -> gtk::Box {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let image = gtk::Image::from_gicon(icon);
    image.set_pixel_size(size);
    let label = gtk::Label::new(Some(name));
    label.set_xalign(0.0);
    label.set_hexpand(true);
    label.set_max_width_chars(1);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    line.append(&image);
    line.append(&label);
    line
}

fn show_error(status: &gtk::Label, error: &str) {
    status.set_text(error);
    status.set_visible(true);
}

fn menu_keys(popup: &gtk::Popover, search: Option<&gtk::SearchEntry>) {
    popup.set_focusable(true);
    popup.connect_map(|popup| {
        popup.grab_focus();
    });
    let search = search.map(ObjectExt::downgrade);
    let anchor = popup.downgrade();
    let controller = gtk::EventControllerKey::new();
    controller.set_propagation_phase(gtk::PropagationPhase::Capture);
    controller.connect_key_pressed(move |_, key, _, _| {
        let Some(popup) = anchor.upgrade() else {
            return glib::Propagation::Proceed;
        };
        if key == gdk::Key::Escape {
            popup.popdown();
            return glib::Propagation::Stop;
        }
        let editing = search
            .as_ref()
            .and_then(glib::WeakRef::upgrade)
            .is_some_and(|search| {
                popup
                    .root()
                    .and_then(|root| gtk::prelude::RootExt::focus(&root))
                    .is_some_and(|focused| focused == search || focused.is_ancestor(&search))
            });
        if editing
            && !matches!(
                key,
                gdk::Key::Tab
                    | gdk::Key::ISO_Left_Tab
                    | gdk::Key::KP_Tab
                    | gdk::Key::Return
                    | gdk::Key::KP_Enter
                    | gdk::Key::ISO_Enter
                    | gdk::Key::Up
                    | gdk::Key::Down
                    | gdk::Key::KP_Up
                    | gdk::Key::KP_Down
            )
        {
            // Text entry and editing remain available once the search field is clicked.
            glib::Propagation::Proceed
        } else {
            glib::Propagation::Stop
        }
    });
    popup.add_controller(controller);
}

impl Drop for Menu {
    fn drop(&mut self) {
        if let Some(handler) = self.applications_changed.take() {
            self.applications_monitor.disconnect(handler);
        }
    }
}

impl Menu {
    fn connect(self: &Rc<Self>, popup: &gtk::Popover) {
        menu_keys(popup, Some(&self.search));
        let weak = Rc::downgrade(self);
        popup.connect_hide(move |_| {
            if let Some(menu) = weak.upgrade() {
                menu.close_context();
            }
        });
        let menu = self.clone();
        popup.connect_show(move |_| {
            menu.refresh_applications();
            menu.page.set(Page::Home);
            menu.status.set_visible(false);
            if menu.search.text().is_empty() {
                menu.render();
            } else {
                menu.search.set_text("");
            }
        });
        let weak = Rc::downgrade(self);
        let changed = self.applications_monitor.connect_changed(move |_| {
            let Some(menu) = weak.upgrade() else { return };
            if !menu.applications_dirty.replace(true) && menu.is_open() {
                let weak = Rc::downgrade(&menu);
                glib::idle_add_local_once(move || {
                    if let Some(menu) = weak.upgrade()
                        && menu.is_open()
                        && menu.refresh_applications()
                    {
                        menu.render();
                    }
                });
            }
        });
        self.applications_changed.set(Some(changed));
        let weak = Rc::downgrade(self);
        self.navigation.connect_clicked(move |_| {
            let Some(menu) = weak.upgrade() else { return };
            if !menu.search.text().trim().is_empty() {
                menu.search.set_text("");
                return;
            }
            menu.go(match menu.page.get() {
                Page::Home => Page::Categories,
                Page::Categories => Page::Home,
                Page::Category(_) => Page::Categories,
            });
        });
        let weak = Rc::downgrade(self);
        self.search.connect_changed(move |_| {
            if let Some(menu) = weak.upgrade() {
                menu.render();
            }
        });
        let weak = Rc::downgrade(self);
        self.list.connect_row_activated(move |_, row| {
            if let Some(menu) = weak.upgrade() {
                menu.activate(row.index() as usize);
            }
        });
    }

    fn is_open(&self) -> bool {
        self.popup.upgrade().is_some_and(|popup| popup.is_visible())
    }

    fn refresh_applications(&self) -> bool {
        if self.applications_dirty.replace(false) {
            // Enumerating the catalog also re-arms AppInfoMonitor's changed signal.
            *self.applications.borrow_mut() = apps::entries()
                .into_iter()
                .filter_map(Application::new)
                .collect();
            true
        } else {
            false
        }
    }

    fn go(self: &Rc<Self>, page: Page) {
        self.page.set(page);
        self.status.set_visible(false);
        self.render();
    }

    fn render(self: &Rc<Self>) {
        self.close_context();
        while let Some(row) = self.list.first_child() {
            self.list.remove(&row);
        }
        self.rows.borrow_mut().clear();
        let apps = self.applications.borrow();
        let pinned = self.config.pinned();
        let query = self.search.text().to_lowercase();
        let searching = !query.trim().is_empty();
        let (caption, arrow) = if searching {
            (tr("clear-search"), "edit-clear-symbolic")
        } else if matches!(self.page.get(), Page::Home) {
            (tr("all-applications"), "go-next-symbolic")
        } else {
            (tr("back"), "go-previous-symbolic")
        };
        self.navigation_text.set_text(caption);
        self.navigation_icon.set_icon_name(Some(arrow));
        if searching {
            for (index, app) in apps.iter().enumerate() {
                if query
                    .split_whitespace()
                    .all(|term| app.terms.contains(term))
                {
                    self.app_row(index, app, &pinned);
                }
            }
        } else {
            match self.page.get() {
                Page::Home => {
                    for id in &pinned {
                        if let Some((index, app)) =
                            apps.iter().enumerate().find(|(_, app)| app.id == *id)
                        {
                            self.app_row(index, app, &pinned);
                        } else {
                            let (name, icon) = apps::shortcut_details(id);
                            self.row(&name, &icon, Item::Shortcut(id.clone()), Some((id, true)));
                        }
                    }
                }
                Page::Categories => {
                    self.row(
                        tr("all-applications"),
                        &category_icon("view-grid-symbolic", self.colorful_categories),
                        Item::Category(ALL_APPS),
                        None,
                    );
                    for (index, (_, name, icon)) in CATEGORIES.iter().enumerate() {
                        if apps.iter().any(|app| app.categories.contains(&index)) {
                            self.row(
                                tr(name),
                                &category_icon(icon, self.colorful_categories),
                                Item::Category(index),
                                None,
                            );
                        }
                    }
                }
                Page::Category(category) => {
                    for (index, app) in apps.iter().enumerate() {
                        if category == ALL_APPS || app.categories.contains(&category) {
                            self.app_row(index, app, &pinned);
                        }
                    }
                }
            }
        }
        if self.rows.borrow().is_empty() {
            let message = if searching {
                tr("no-results")
            } else if matches!(self.page.get(), Page::Home) {
                tr("pin-applications-from-the-category-list")
            } else {
                tr("no-applications")
            };
            let empty = gtk::Label::new(Some(message));
            empty.set_wrap(true);
            empty.set_margin_top(12);
            empty.set_margin_start(5);
            empty.set_margin_end(5);
            let row = gtk::ListBoxRow::builder()
                .selectable(false)
                .activatable(false)
                .child(&empty)
                .build();
            self.list.append(&row);
        }
        self.scroll.vadjustment().set_value(0.0);
    }

    fn app_row(self: &Rc<Self>, index: usize, entry: &Application, pinned: &[String]) {
        let icon = entry
            .app
            .icon()
            .unwrap_or_else(|| gio::ThemedIcon::new("application-x-executable").upcast());
        self.row(
            &entry.app.display_name(),
            &icon,
            Item::Application(index),
            Some((&entry.id, pinned.contains(&entry.id))),
        );
    }

    fn row(
        self: &Rc<Self>,
        title: &str,
        icon: &gio::Icon,
        action: Item,
        pin: Option<(&str, bool)>,
    ) {
        let size = if matches!(self.page.get(), Page::Home) && self.search.text().trim().is_empty()
        {
            self.pinned_icon_size
        } else {
            self.app_icon_size
        };
        let line = label_with_icon(title, icon, size);
        line.set_margin_start(7);
        line.set_margin_end(7);
        line.set_margin_top(3);
        line.set_margin_bottom(3);
        if let Some((id, pinned)) = pin {
            let (icon, text) = pin_icon(pinned);
            let star = icon_button(icon, text, 16);
            let id = id.to_owned();
            let weak = Rc::downgrade(self);
            star.connect_clicked(move |star| {
                let Some(menu) = weak.upgrade() else { return };
                let Some(pinned) = menu.toggle_pin(&id) else {
                    return;
                };
                if matches!(menu.page.get(), Page::Home) && menu.search.text().trim().is_empty() {
                    menu.render();
                } else {
                    let (icon, text) = pin_icon(pinned);
                    star.set_child(Some(&small_icon(icon)));
                    star.set_tooltip_text(Some(text));
                    star.update_property(&[gtk::accessible::Property::Label(text)]);
                }
            });
            line.append(&star);
        } else {
            line.append(&small_icon("go-next-symbolic"));
        }
        let row = gtk::ListBoxRow::builder().child(&line).build();
        if matches!(self.page.get(), Page::Home) && self.search.text().trim().is_empty() {
            super::menu_drag::bind(&row);
        }
        if let Some((id, _)) = pin {
            let click = super::gesture(3);
            let id = id.to_owned();
            let weak = Rc::downgrade(self);
            let row_ref = row.downgrade();
            click.connect_pressed(move |click, _, x, y| {
                if let (Some(menu), Some(row)) = (weak.upgrade(), row_ref.upgrade()) {
                    click.set_state(gtk::EventSequenceState::Claimed);
                    menu.open_context(&row, &id, x as i32, y as i32);
                }
            });
            row.add_controller(click);
        }
        self.rows.borrow_mut().push(action);
        self.list.append(&row);
    }

    fn close_context(&self) {
        if let Some(context) = self.context.take() {
            context.popdown();
            context.unparent();
        }
    }

    fn open_context(self: &Rc<Self>, row: &gtk::ListBoxRow, id: &str, x: i32, y: i32) {
        self.close_context();
        let context = gtk::Popover::builder()
            .position(gtk::PositionType::Bottom)
            .has_arrow(false)
            .pointing_to(&gdk::Rectangle::new(x, y, 1, 1))
            .build();
        context.add_css_class("applications-context");
        menu_keys(&context, None);
        let actions = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let launch = gtk::Button::with_label(tr("launch"));
        launch.add_css_class("flat");
        actions.append(&launch);
        let weak = Rc::downgrade(self);
        apps::append_desktop_actions(&actions, id, move || {
            if let Some(menu) = weak.upgrade() {
                menu.close_context();
                if let Some(popup) = menu.popup.upgrade() {
                    popup.popdown();
                }
            }
        });
        if let Some(panel_id) = match id {
            "@files" | "@terminal" | "@browser" => Some(id.into()),
            _ => apps::resolve(id).and_then(|app| app.id()),
        } {
            let (label, pinned) = self.launchers.action(&panel_id);
            let pin = gtk::Button::with_label(label);
            pin.add_css_class("flat");
            actions.append(&pin);
            let weak = Rc::downgrade(self);
            pin.connect_clicked(move |_| {
                if let Some(menu) = weak.upgrade() {
                    menu.close_context();
                    match menu.launchers.set(&panel_id, pinned) {
                        Ok(()) => menu.status.set_visible(false),
                        Err(error) => show_error(&menu.status, &error.to_string()),
                    }
                }
            });
        }
        let unpin = gtk::Button::with_label(tr("unpin-from-menu"));
        unpin.add_css_class("flat");
        unpin.set_visible(self.config.pinned().iter().any(|pin| pin == id));
        actions.append(&unpin);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .max_content_height(300)
            .propagate_natural_width(true)
            .propagate_natural_height(true)
            .child(&actions)
            .build();
        context.set_child(Some(&scroll));
        context.set_parent(row);
        let weak = Rc::downgrade(self);
        let id = id.to_owned();
        unpin.connect_clicked(move |_| {
            if let Some(menu) = weak.upgrade() {
                menu.close_context();
                if menu.set_pin(&id, false) {
                    menu.render();
                }
            }
        });
        let weak = Rc::downgrade(self);
        let row_ref = row.downgrade();
        launch.connect_clicked(move |_| {
            if let (Some(menu), Some(row)) = (weak.upgrade(), row_ref.upgrade()) {
                let index = row.index();
                menu.close_context();
                if index >= 0 {
                    menu.activate(index as usize);
                }
            }
        });
        self.list.select_row(Some(row));
        self.context.replace(Some(context.clone()));
        context.popup();
    }

    fn move_pin(self: &Rc<Self>, from: usize, next: usize) -> bool {
        if !matches!(self.page.get(), Page::Home) || !self.search.text().trim().is_empty() {
            return false;
        }
        let mut order = self.config.pinned();
        if from >= order.len() || next >= order.len() {
            return false;
        }
        if from == next {
            return true;
        }
        let id = order.remove(from);
        order.insert(next, id);
        if let Err(error) = self.config.update(|candidate| {
            candidate
                .keys
                .set_string("menu-pinned", "items", &order.join(", "));
        }) {
            show_error(&self.status, &error.to_string());
            return false;
        }
        self.status.set_visible(false);
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(menu) = weak.upgrade() {
                menu.render();
            }
        });
        true
    }

    fn toggle_pin(&self, id: &str) -> Option<bool> {
        let pinned = !self.config.pinned().iter().any(|pin| pin == id);
        self.set_pin(id, pinned).then_some(pinned)
    }

    fn set_pin(&self, id: &str, pinned: bool) -> bool {
        let mut pins = self.config.pinned();
        if pinned {
            if !pins.iter().any(|pin| pin == id) {
                pins.push(id.to_owned());
            }
        } else {
            pins.retain(|pin| pin != id);
        }
        let previous = self.config.keys.string("menu-pinned", "items").ok();
        self.config
            .keys
            .set_string("menu-pinned", "items", &pins.join(", "));
        if let Err(error) = self.config.save() {
            if let Some(previous) = previous {
                self.config
                    .keys
                    .set_string("menu-pinned", "items", &previous);
            } else {
                let _ = self.config.keys.remove_key("menu-pinned", "items");
            }
            show_error(&self.status, &error.to_string());
            return false;
        }
        self.status.set_visible(false);
        true
    }

    fn activate(self: &Rc<Self>, index: usize) {
        let item = self.rows.borrow().get(index).cloned();
        let result = match item {
            Some(Item::Category(index)) => {
                self.go(Page::Category(index));
                return;
            }
            Some(Item::Shortcut(id)) => apps::launch_shortcut(&id),
            Some(Item::Application(index)) => {
                apps::launch(self.applications.borrow()[index].app.upcast_ref(), &[])
            }
            None => return,
        };
        match result {
            Ok(()) => {
                if let Some(popup) = self.popup.upgrade() {
                    popup.popdown();
                }
            }
            Err(error) => show_error(&self.status, &error),
        }
    }
}

fn pin_icon(pinned: bool) -> (&'static str, &'static str) {
    if pinned {
        ("starred-symbolic", tr("unpin"))
    } else {
        ("non-starred-symbolic", tr("pin"))
    }
}

fn shortcut_row(title: &str, icon: &gio::Icon, size: i32) -> gtk::Button {
    let button = gtk::Button::new();
    button.add_css_class("flat");
    button.add_css_class("applications-action");
    button.set_tooltip_text(Some(title));
    button.set_child(Some(&label_with_icon(title, icon, size)));
    button
}

fn open_folder(path: &Path) -> Result<(), String> {
    if !path.is_dir() {
        return Err(tr_format(
            "folder-unavailable",
            &[("a1", format!("{}", path.display()))],
        ));
    }
    let uri = gio::File::for_path(path).uri();
    let context = gdk::Display::default().map(|display| display.app_launch_context());
    gio::AppInfo::launch_default_for_uri(&uri, context.as_ref()).map_err(|error| error.to_string())
}

fn shortcuts(
    popup: &gtk::Popover,
    config: Rc<Config>,
    status: &gtk::Label,
    size: i32,
    open_settings: impl Fn() + 'static,
) -> gtk::ScrolledWindow {
    let rows = gtk::ListBox::new();
    rows.set_selection_mode(gtk::SelectionMode::None);
    rows.add_css_class("menu-places");
    let custom_places = config.custom_places();
    let available = config.menu_places(&custom_places);
    let mut visible = Vec::new();
    let mut shown = std::collections::HashSet::new();
    let open_settings = Rc::new(open_settings);
    for id in &available {
        let custom = custom_places.iter().find(|place| place.id == *id);
        let (name, icon, directory) = match id.as_str() {
            "settings" => (tr("settings"), "preferences-system-symbolic", None),
            "terminal" => (tr("terminal"), "utilities-terminal-symbolic", None),
            "home" => (tr("home-folder"), "user-home-symbolic", None),
            "documents" => (
                tr("documents"),
                "folder-documents-symbolic",
                Some(glib::UserDirectory::Documents),
            ),
            "downloads" => (
                tr("downloads"),
                "folder-download-symbolic",
                Some(glib::UserDirectory::Downloads),
            ),
            "pictures" => (
                tr("pictures"),
                "folder-pictures-symbolic",
                Some(glib::UserDirectory::Pictures),
            ),
            "music" => (
                tr("music"),
                "folder-music-symbolic",
                Some(glib::UserDirectory::Music),
            ),
            "videos" => (
                tr("videos"),
                "folder-videos-symbolic",
                Some(glib::UserDirectory::Videos),
            ),
            _ => {
                let Some(place) = custom else { continue };
                (place.name.as_str(), place.icon.as_str(), None)
            }
        };
        let folder = if let Some(place) = custom {
            Some(place.path.clone())
        } else if matches!(id.as_str(), "settings" | "terminal") {
            None
        } else {
            let path = match directory {
                Some(directory) => glib::user_special_dir(directory),
                None => Some(glib::home_dir()),
            };
            let Some(path) = path.filter(|path| path.is_dir() && shown.insert(path.clone())) else {
                continue;
            };
            Some(path)
        };
        let icon_path = Path::new(icon);
        let image = if icon_path.is_absolute() && icon_path.is_file() {
            gio::FileIcon::new(&gio::File::for_path(icon_path)).upcast()
        } else {
            let icon = if icon.is_empty() || icon_path.is_absolute() {
                "folder-symbolic"
            } else {
                icon
            };
            gio::ThemedIcon::from_names(&[icon, "folder-symbolic"]).upcast()
        };
        let button = shortcut_row(name, &image, size);
        let popup = popup.downgrade();
        let message = status.clone();
        let open_settings = open_settings.clone();
        let key = id.clone();
        button.connect_clicked(move |_| {
            let result = if let Some(folder) = &folder {
                open_folder(folder)
            } else if key == "terminal" {
                apps::launch_shortcut("@terminal")
            } else {
                Ok(())
            };
            match result {
                Ok(()) => {
                    if let Some(popup) = popup.upgrade() {
                        popup.popdown();
                    }
                    if key == "settings" {
                        open_settings();
                    }
                }
                Err(error) => show_error(&message, &error),
            }
        });
        let row = gtk::ListBoxRow::builder()
            .activatable(false)
            .child(&button)
            .build();
        row.set_widget_name(id);
        super::menu_drag::bind(&row);
        rows.append(&row);
        visible.push(id.clone());
    }
    let order = Rc::new(RefCell::new(visible));
    let sort_order = order.clone();
    rows.set_sort_func(move |left, right| {
        let order = sort_order.borrow();
        let index =
            |row: &gtk::ListBoxRow| order.iter().position(|id| id == row.widget_name().as_str());
        index(left).cmp(&index(right)).into()
    });
    let list = rows.downgrade();
    let status = status.clone();
    super::menu_drag::attach(&rows, move |from, next| {
        if from == next {
            return true;
        }
        let current = order.borrow();
        let mut sorted = current.clone();
        let id = sorted.remove(from);
        sorted.insert(next, id);
        let mut visible = sorted.iter();
        let saved: Vec<_> = config
            .menu_places(&custom_places)
            .into_iter()
            .map(|id| {
                if current.contains(&id) {
                    visible.next().cloned().unwrap_or(id)
                } else {
                    id
                }
            })
            .collect();
        drop(current);
        if let Err(error) = config.update(|candidate| {
            candidate
                .keys
                .set_string("menu", "places", &saved.join(", "));
        }) {
            show_error(&status, &error.to_string());
            return false;
        }
        order.replace(sorted);
        let list = list.clone();
        glib::idle_add_local_once(move || {
            if let Some(list) = list.upgrade() {
                list.invalidate_sort();
            }
        });
        true
    });
    scrolled(&rows)
}

fn system_actions(
    win: &gtk::Window,
    popup: &gtk::Popover,
    status: &gtk::Label,
    config: &Config,
    size: i32,
    width: i32,
) -> gtk::FlowBox {
    // Limit the natural width to the right column, allowing room for button padding.
    let per_row = ((width - 9) / (size + 18)).clamp(1, 5) as u32;
    let actions = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .activate_on_single_click(false)
        .focusable(false)
        .column_spacing(1)
        .row_spacing(2)
        .min_children_per_line(1)
        .max_children_per_line(per_row)
        .build();
    let enabled = config.menu_choices("actions", config::MENU_ACTIONS);
    for (id, icon, text, command, args, confirm) in [
        (
            "lock",
            "system-lock-screen-symbolic",
            tr("lock-screen"),
            "",
            &[][..],
            false,
        ),
        (
            "suspend",
            "weather-clear-night-symbolic",
            tr("suspend"),
            "",
            &[][..],
            false,
        ),
        (
            "logout",
            "system-log-out-symbolic",
            tr("log-out-of-labwc"),
            "labwc",
            &["--exit"][..],
            true,
        ),
        (
            "reboot",
            "system-reboot-symbolic",
            tr("restart"),
            "systemctl",
            &["reboot"][..],
            true,
        ),
        (
            "shutdown",
            "system-shutdown-symbolic",
            tr("shut-down"),
            "systemctl",
            &["poweroff"][..],
            true,
        ),
    ] {
        if !enabled.iter().any(|item| item == id) {
            continue;
        }
        let item = icon_button(icon, text, size);
        item.add_css_class("system-action");
        let win = win.downgrade();
        let popup = popup.downgrade();
        let status = status.clone();
        item.connect_clicked(move |item| {
            if id == "suspend" {
                item.set_sensitive(false);
                status.set_visible(false);
                let item = item.downgrade();
                let popup = popup.clone();
                let status = status.downgrade();
                glib::spawn_future_local(async move {
                    let result = desktop_session::request_suspend(true).await;
                    if let Some(item) = item.upgrade() {
                        item.set_sensitive(true);
                    }
                    match result {
                        Ok(()) => {
                            if let Some(popup) = popup.upgrade() {
                                popup.popdown();
                            }
                        }
                        Err(error) => {
                            eprintln!(
                                "{}",
                                tr_format("could-not-suspend", &[("error", format!("{}", error))])
                            );
                            if let Some(status) = status.upgrade() {
                                show_error(
                                    &status,
                                    &tr_format(
                                        "could-not-suspend-2",
                                        &[("error", format!("{}", error))],
                                    ),
                                );
                            }
                        }
                    }
                });
                return;
            }
            if id == "lock" {
                status.set_visible(false);
                if let Some(popup) = popup.upgrade() {
                    popup.popdown();
                }
                let popup = popup.clone();
                let status = status.downgrade();
                glib::idle_add_local_once(move || {
                    if let Err(error) = desktop_session::request_lock() {
                        eprintln!(
                            "{}",
                            tr_format(
                                "could-not-lock-the-screen",
                                &[("error", format!("{}", error))]
                            )
                        );
                        if let Some(popup) = popup.upgrade() {
                            popup.popup();
                        }
                        if let Some(status) = status.upgrade() {
                            show_error(
                                &status,
                                &tr_format(
                                    "could-not-lock-the-screen-2",
                                    &[("error", format!("{}", error))],
                                ),
                            );
                        }
                    }
                });
                return;
            }
            if let Some(popup) = popup.upgrade() {
                popup.popdown();
            }
            let invoke = move || {
                if let Err(error) = apps::run_command(command, args) {
                    eprintln!("{error}");
                }
            };
            if confirm {
                let dialog = gtk::AlertDialog::builder()
                    .message(text)
                    .detail(tr("confirm-this-action"))
                    .buttons([tr("cancel"), text])
                    .cancel_button(0)
                    .default_button(0)
                    .modal(true)
                    .build();
                dialog.choose(
                    win.upgrade().as_ref(),
                    gio::Cancellable::NONE,
                    move |response| {
                        if response == Ok(1) {
                            invoke();
                        }
                    },
                );
            } else {
                invoke();
            }
        });
        let child = gtk::FlowBoxChild::new();
        child.set_focusable(false);
        child.set_child(Some(&item));
        actions.append(&child);
    }
    actions
}
