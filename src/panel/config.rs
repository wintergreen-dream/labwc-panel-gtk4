use crate::panel::i18n::{message as tr_format, text as tr};
use gtk::glib::{self, KeyFile, KeyFileFlags};
use std::{
    env, fs,
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

const KEY_FILE_FLAGS: KeyFileFlags =
    KeyFileFlags::KEEP_COMMENTS.union(KeyFileFlags::KEEP_TRANSLATIONS);
const LAYOUT_VERSION: i32 = 10;

pub const LAYOUT: &str = "menu, launchers, tasks, stretch, wifi, bluetooth, volume, brightness, battery, keyboard, memory, theme, screenshot, clipboard, displays, notifications, locking, tray, clock, desktop";
const SYSTEM_MODULES: &[&str] = &["volume", "brightness", "battery"];
pub const LAUNCHERS: &str = "@files, @terminal, @browser";
pub const DEFAULT_TRAY: &str = "bluetooth, volume, brightness, theme, locking";
pub const TRAY_INDICATORS: &[(&str, &str)] = &[
    ("wifi", "Wi-Fi"),
    ("bluetooth", "Bluetooth"),
    ("volume", "volume"),
    ("brightness", "brightness"),
    ("battery", "battery"),
    ("keyboard", "layout"),
    ("memory", "system-load"),
    ("theme", "theme"),
    ("screenshot", "screenshots"),
    ("clipboard", "clipboard"),
    ("displays", "displays"),
    ("notifications", "notifications-center"),
    ("locking", "lock-indicator"),
    ("clock", "clock-and-date"),
];
pub const PANEL_ICON_SIZES: [(&str, &str, i32); 3] = [
    ("launcher-icon-size", "shortcut-icons", 32),
    ("task-icon-size", "window-icons", 32),
    ("indicator-icon-size", "indicator-icons", 24),
];

pub fn is_indicator(id: &str) -> bool {
    TRAY_INDICATORS.iter().any(|(key, _)| *key == id)
}

pub fn set_tray_placement(hidden: &mut Vec<String>, id: &str, in_tray: bool) {
    if in_tray {
        if !hidden.iter().any(|key| key == id) {
            hidden.push(id.to_owned());
        }
    } else {
        hidden.retain(|key| key != id);
    }
}

pub const MENU_PLACES: &[(&str, &str)] = &[
    ("settings", "panel-settings"),
    ("terminal", "terminal"),
    ("home", "home-folder"),
    ("documents", "documents"),
    ("downloads", "downloads"),
    ("pictures", "pictures"),
    ("music", "music"),
    ("videos", "videos"),
];
const CUSTOM_PLACE_PREFIX: &str = "custom-place:";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomPlace {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub icon: String,
}

impl CustomPlace {
    pub fn new(path: PathBuf, name: &str, icon: &str) -> Self {
        let name = if name.trim().is_empty() {
            path.file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned()
        } else {
            name.trim().to_owned()
        };
        Self {
            id: format!("{CUSTOM_PLACE_PREFIX}{}", glib::uuid_string_random()),
            name,
            path,
            icon: icon.trim().to_owned(),
        }
    }
}

pub const MENU_ACTIONS: &[(&str, &str)] = &[
    ("lock", "lock-screen"),
    ("suspend", "suspend"),
    ("logout", "log-out-of-labwc"),
    ("reboot", "restart"),
    ("shutdown", "shut-down"),
];
pub const MONITOR_MODES: &[(&str, &str)] = &[
    ("ram", "icon-and-ram-usage"),
    ("cpu", "icon-and-cpu-load"),
    ("icon", "icon-only"),
];

pub const CLOCK_FORMATS: &[(&str, &str)] = &[
    ("date-time", "date-and-time-sat-21-nov-22-15"),
    ("time", "time-only-22-15"),
    ("numeric", "numeric-date-and-time-21-11-2026-22-15"),
    ("date", "date-only-sat-21-nov"),
];
pub const COMPONENTS: &[(&str, &str)] = &[
    ("menu", "menu"),
    ("launchers", "shortcuts"),
    ("tasks", "windows"),
    ("stretch", "flexible-spacer"),
    ("wifi", "Wi-Fi"),
    ("bluetooth", "Bluetooth"),
    ("volume", "volume"),
    ("brightness", "brightness"),
    ("battery", "power"),
    ("keyboard", "layout"),
    ("memory", "system-load"),
    ("theme", "light-and-dark-themes"),
    ("screenshot", "screenshots"),
    ("clipboard", "clipboard"),
    ("displays", "displays"),
    ("notifications", "notifications-center"),
    ("locking", "lock-indicator"),
    ("tray", "tray"),
    ("clock", "clock-and-date"),
    ("desktop", "desktop"),
    ("spacer:6", "spacer"),
];
pub const SWITCH_COMMAND: &str = "ydotool key 29:1 42:1 42:0 29:0";

pub const MENU_GROUP: &str = "menu";
pub const MENU_BUTTON_GROUP: &str = "menu-button";
pub const MENU_ICON: &str = "view-app-grid-symbolic";
pub const MENU_MODES: &[(&str, &str)] = &[
    ("text", "text-only"),
    ("icon", "icon-only"),
    ("both", "icon-and-text"),
];

#[derive(Clone, Copy)]
pub struct MenuNumber {
    pub group: &'static str,
    pub key: &'static str,
    pub label: &'static str,
    pub default: i32,
    pub min: i32,
    pub max: i32,
}

impl MenuNumber {
    pub const fn new(
        group: &'static str,
        key: &'static str,
        label: &'static str,
        default: i32,
        min: i32,
        max: i32,
    ) -> Self {
        Self {
            group,
            key,
            label,
            default,
            min,
            max,
        }
    }
}

pub const MENU_WIDTH: MenuNumber =
    MenuNumber::new(MENU_GROUP, "width", "menu-width", 550, 450, 1200);
pub const MENU_HEIGHT: MenuNumber =
    MenuNumber::new(MENU_GROUP, "height", "menu-height", 550, 300, 1000);
pub const PINNED_ICON_SIZE: MenuNumber = MenuNumber::new(
    MENU_GROUP,
    "pinned-icon-size",
    "pinned-app-icons",
    32,
    8,
    64,
);
pub const APP_ICON_SIZE: MenuNumber = MenuNumber::new(
    MENU_GROUP,
    "app-icon-size",
    "application-list-icons",
    24,
    8,
    64,
);
pub const SHORTCUT_ICON_SIZE: MenuNumber = MenuNumber::new(
    MENU_GROUP,
    "shortcut-icon-size",
    "shortcut-icons-2",
    16,
    8,
    64,
);
pub const ACTION_ICON_SIZE: MenuNumber = MenuNumber::new(
    MENU_GROUP,
    "action-icon-size",
    "system-action-icons",
    16,
    8,
    40,
);
pub const MENU_BUTTON_ICON_SIZE: MenuNumber = MenuNumber::new(
    MENU_BUTTON_GROUP,
    "icon-size",
    "button-icon-size",
    24,
    8,
    96,
);

#[derive(Clone)]
pub struct Options {
    pub settings_window: bool,
    pub path: PathBuf,
    pub height: Option<i32>,
    pub task_width: Option<i32>,
}

impl Options {
    pub fn parse() -> Result<Option<Self>, Box<dyn std::error::Error>> {
        let base = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
            .ok_or_else(|| tr("home-directory-unavailable"))?;
        let mut options = Self {
            settings_window: false,
            path: base.join("labwc-panel/panel.ini"),
            height: None,
            task_width: None,
        };
        let mut args = env::args_os().skip(1);
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some("--version") => {
                    println!("labwc-panel-gtk4 {}", env!("CARGO_PKG_VERSION"));
                    return Ok(None);
                }
                Some("--help" | "-h") => {
                    println!(
                        "labwc-panel-gtk4 [--config PATH] [--height 16..128] [--task-width 48..512]\nlabwc-panel-gtk4 --lock-screen"
                    );
                    return Ok(None);
                }
                Some("--settings-window") => options.settings_window = true,
                Some("--config") => {
                    options.path = args
                        .next()
                        .ok_or_else(|| tr("specify-a-path-after-config"))?
                        .into()
                }
                Some("--height" | "--task-width") => {
                    let value: i32 = args
                        .next()
                        .and_then(|s| s.into_string().ok())
                        .ok_or_else(|| tr("specify-a-size"))?
                        .parse()?;
                    if arg == "--height" && (16..=128).contains(&value) {
                        options.height = Some(value);
                    } else if arg == "--task-width" && (48..=512).contains(&value) {
                        options.task_width = Some(value);
                    } else {
                        return Err(tr_format(
                            "size-out-of-range-for",
                            &[("a1", format!("{}", arg.to_string_lossy()))],
                        )
                        .into());
                    }
                }
                _ => {
                    return Err(tr_format(
                        "unknown-argument",
                        &[("a1", format!("{}", arg.to_string_lossy()))],
                    )
                    .into());
                }
            }
        }
        Ok(Some(options))
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum PanelEdge {
    #[default]
    Bottom,
    Top,
    Left,
    Right,
}

impl PanelEdge {
    pub const ALL: [Self; 4] = [Self::Bottom, Self::Top, Self::Left, Self::Right];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Bottom => "bottom",
            Self::Top => "top",
            Self::Left => "left",
            Self::Right => "right",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Bottom => "panel-edge-bottom",
            Self::Top => "panel-edge-top",
            Self::Left => "panel-edge-left",
            Self::Right => "panel-edge-right",
        }
    }

    pub const fn vertical(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

pub struct Config {
    pub options: Options,
    pub keys: KeyFile,
}

pub fn split(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect()
}

impl Config {
    pub fn load(options: Options) -> Result<Self, glib::Error> {
        let keys = KeyFile::new();
        if options.path.exists() {
            keys.load_from_file(&options.path, KEY_FILE_FLAGS)?;
        } else {
            keys.load_from_data(include_str!("../../panel.ini"), KEY_FILE_FLAGS)?;
        }
        Ok(Self::with_migrations(options, keys))
    }

    fn with_migrations(options: Options, keys: KeyFile) -> Self {
        if let Ok(previous) = keys.string("menu", "pinned") {
            if !keys.has_key("menu-pinned", "items").unwrap_or(false) {
                keys.set_string("menu-pinned", "items", &previous);
            }
            let _ = keys.remove_key("menu", "pinned");
        }
        if let Ok(previous) = keys.string("panel", "layout") {
            let mut items = split(previous.trim_matches('"'));
            let version = keys.integer("panel", "layout-version").unwrap_or(1);
            if version < 5
                && let Some(position) = items.iter().position(|item| item == "tray")
            {
                let replacement = SYSTEM_MODULES
                    .iter()
                    .filter(|name| !items.iter().any(|item| item == **name))
                    .map(|name| (*name).to_owned())
                    .collect::<Vec<_>>();
                items.splice(position..=position, replacement);
                items.retain(|item| item != "tray");
            }
            if version < 2
                && !items.iter().any(|item| item == "wifi")
                && let Some(position) = items
                    .iter()
                    .position(|item| SYSTEM_MODULES.contains(&item.as_str()))
            {
                items.insert(position, "wifi".to_owned());
            }
            if version < 3 && !items.iter().any(|item| item == "theme") {
                let position = items
                    .iter()
                    .position(|item| matches!(item.as_str(), "clock" | "desktop"));
                items.insert(position.unwrap_or(items.len()), "theme".to_owned());
            }
            if version < 4
                && !items.iter().any(|item| item == "bluetooth")
                && let Some(position) = items.iter().position(|item| item == "wifi")
            {
                items.insert(position + 1, "bluetooth".to_owned());
            }
            if version < 6 && !items.iter().any(|item| item == "screenshot") {
                let position = items
                    .iter()
                    .position(|item| matches!(item.as_str(), "tray" | "clock" | "desktop"))
                    .unwrap_or(items.len());
                items.insert(position, "screenshot".to_owned());
            }
            if version < 7 && !items.iter().any(|item| item == "clipboard") {
                let position = items
                    .iter()
                    .position(|item| matches!(item.as_str(), "tray" | "clock" | "desktop"))
                    .unwrap_or(items.len());
                items.insert(position, "clipboard".to_owned());
            }
            if version < 8 && !items.iter().any(|item| item == "displays") {
                let position = items
                    .iter()
                    .position(|item| matches!(item.as_str(), "tray" | "clock" | "desktop"))
                    .unwrap_or(items.len());
                items.insert(position, "displays".to_owned());
            }
            if version < 9 && !items.iter().any(|item| item == "notifications") {
                let position = items
                    .iter()
                    .position(|item| matches!(item.as_str(), "tray" | "clock" | "desktop"))
                    .unwrap_or(items.len());
                items.insert(position, "notifications".to_owned());
            }
            if version < 10 && !items.iter().any(|item| item == "locking") {
                let position = items
                    .iter()
                    .position(|item| matches!(item.as_str(), "tray" | "clock" | "desktop"))
                    .unwrap_or(items.len());
                items.insert(position, "locking".to_owned());
                let mut tray = keys
                    .string("tray", "items")
                    .map_or_else(|_| split(DEFAULT_TRAY), |items| split(&items));
                set_tray_placement(&mut tray, "locking", true);
                keys.set_string("tray", "items", &tray.join(", "));
            }
            keys.set_string("panel", "layout", &items.join(", "));
        }
        if keys.integer("panel", "layout-version").unwrap_or(1) < LAYOUT_VERSION {
            keys.set_integer("panel", "layout-version", LAYOUT_VERSION);
        }
        Self { options, keys }
    }

    pub fn get(&self, section: &str, key: &str, default: &str) -> String {
        self.keys
            .string(section, key)
            .map_or_else(|_| default.to_owned(), |v| v.trim_matches('"').to_string())
    }

    pub fn colorful_category_icons(&self) -> bool {
        self.get(MENU_GROUP, "category-icons", "symbolic") == "full-color"
    }

    pub fn custom_menu_label(&self) -> String {
        let label = self.get(MENU_BUTTON_GROUP, "text", "");
        if label.trim() == "Меню" {
            String::new()
        } else {
            label
        }
    }

    pub fn size(&self, key: &str) -> i32 {
        let (default, min, max) = if key == "height" {
            (44, 16, 128)
        } else {
            (160, 48, 512)
        };
        self.keys
            .integer("panel", key)
            .unwrap_or(default)
            .clamp(min, max)
    }

    pub fn height(&self) -> i32 {
        self.options.height.unwrap_or_else(|| self.size("height"))
    }
    pub fn panel_edge(&self) -> PanelEdge {
        let edge = self.get("panel", "edge", "bottom");
        PanelEdge::ALL
            .into_iter()
            .find(|candidate| candidate.key() == edge.as_str())
            .unwrap_or_default()
    }

    pub(super) fn taskbar_current_output(&self) -> bool {
        self.keys.boolean("panel", "taskbar-current-output").unwrap_or(false)
    }

    pub fn task_width(&self) -> i32 {
        self.options
            .task_width
            .unwrap_or_else(|| self.size("task-width"))
    }

    pub fn layout(&self) -> Vec<String> {
        let mut items = split(&self.get("panel", "layout", LAYOUT));
        if !items.iter().any(|item| item == "tray") {
            let position = items
                .iter()
                .position(|item| item == "clock")
                .or_else(|| items.iter().position(|item| item == "desktop"))
                .unwrap_or(items.len());
            items.insert(position, "tray".to_owned());
        }
        items
    }

    pub fn tray_items(&self) -> Vec<String> {
        split(&self.get("tray", "items", DEFAULT_TRAY))
    }

    pub fn icon_size(&self, key: &str, default: i32) -> i32 {
        self.keys
            .integer("panel", key)
            .unwrap_or(default)
            .clamp(8, 96)
    }

    pub fn custom_places(&self) -> Vec<CustomPlace> {
        let mut places: Vec<_> = self
            .keys
            .groups()
            .iter()
            .filter(|id| id.starts_with(CUSTOM_PLACE_PREFIX) && !id.contains(','))
            .filter_map(|id| {
                let path = PathBuf::from(self.keys.string(id, "path").ok()?.as_str());
                if !path.is_absolute() {
                    return None;
                }
                let name = self.keys.string(id, "name").unwrap_or_default();
                let icon = self.keys.string(id, "icon").unwrap_or_default();
                Some(CustomPlace {
                    id: id.to_string(),
                    name: if name.is_empty() {
                        path.file_name()
                            .unwrap_or(path.as_os_str())
                            .to_string_lossy()
                            .into_owned()
                    } else {
                        name.into()
                    },
                    path,
                    icon: icon.into(),
                })
            })
            .collect();
        places.sort_by(|a, b| a.id.cmp(&b.id));
        places
    }

    pub fn menu_places(&self, custom: &[CustomPlace]) -> Vec<String> {
        let defaults = MENU_PLACES
            .iter()
            .map(|(id, _)| *id)
            .collect::<Vec<_>>()
            .join(", ");
        let mut seen = std::collections::HashSet::new();
        split(&self.get("menu", "places", &defaults))
            .into_iter()
            .filter(|id| {
                (MENU_PLACES.iter().any(|(key, _)| id == key)
                    || custom.iter().any(|place| place.id == *id))
                    && seen.insert(id.clone())
            })
            .collect()
    }

    pub fn set_custom_places(&self, places: &[CustomPlace]) {
        for group in self.keys.groups() {
            if group.starts_with(CUSTOM_PLACE_PREFIX)
                && !places.iter().any(|place| place.id == group.as_str())
            {
                let _ = self.keys.remove_group(&group);
            }
        }
        for place in places {
            self.keys.set_string(&place.id, "name", &place.name);
            self.keys
                .set_string(&place.id, "path", &place.path.to_string_lossy());
            self.keys.set_string(&place.id, "icon", &place.icon);
        }
    }

    pub fn menu_choices(&self, key: &str, choices: &[(&str, &str)]) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        let defaults = choices
            .iter()
            .map(|(id, _)| *id)
            .collect::<Vec<_>>()
            .join(", ");
        split(&self.get("menu", key, &defaults))
            .into_iter()
            .filter(|id| choices.iter().any(|(key, _)| id == key) && seen.insert(id.clone()))
            .collect()
    }

    pub fn monitor_mode(&self) -> usize {
        let mode = self.get("monitor", "mode", "ram");
        MONITOR_MODES
            .iter()
            .position(|(id, _)| *id == mode)
            .unwrap_or(0)
    }

    pub fn monitor_disks(&self) -> bool {
        self.keys.boolean("monitor", "disks").unwrap_or(true)
    }

    pub fn screenshot_clipboard(&self) -> bool {
        self.keys
            .boolean("screenshot", "copy-to-clipboard")
            .unwrap_or(false)
    }

    pub fn show_indicator_value(&self, id: &str) -> bool {
        (id != "memory" || self.monitor_mode() != 2)
            && self.keys.boolean("indicator-values", id).unwrap_or(true)
    }

    pub fn clock_format(&self) -> usize {
        let format = self.get("clock", "format", CLOCK_FORMATS[0].0);
        CLOCK_FORMATS
            .iter()
            .position(|(id, _)| *id == format)
            .unwrap_or(0)
    }

    pub fn clock_seconds(&self) -> bool {
        self.keys.boolean("clock", "seconds").unwrap_or(false)
    }
    pub fn brightness_device(&self) -> Option<String> {
        let device = self.get("brightness", "device", "");
        (!device.is_empty()).then_some(device)
    }

    pub fn battery_threshold(&self) -> u8 {
        self.keys
            .integer("battery", "low")
            .unwrap_or(15)
            .clamp(0, 100) as u8
    }

    pub fn launchers(&self) -> Vec<String> {
        split(&self.get("launchers", "items", LAUNCHERS))
    }

    pub fn menu_number(&self, option: MenuNumber) -> i32 {
        self.keys
            .integer(option.group, option.key)
            .unwrap_or(option.default)
            .clamp(option.min, option.max)
    }

    pub fn menu_button_mode(&self) -> usize {
        let mode = self.get(MENU_BUTTON_GROUP, "mode", "text");
        MENU_MODES
            .iter()
            .position(|(key, _)| *key == mode)
            .unwrap_or(0)
    }

    pub fn pinned(&self) -> Vec<String> {
        split(&self.get("menu-pinned", "items", ""))
    }

    pub fn export(&self, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
        if path == self.options.path
            || fs::canonicalize(path)
                .ok()
                .zip(fs::canonicalize(&self.options.path).ok())
                .is_some_and(|(destination, active)| destination == active)
        {
            return Err(tr("choose-a-separate-file-for-the-settings-backup").into());
        }
        self.keys.save_to_file(path)?;
        Ok(())
    }

    pub fn restore_from(&self, path: &Path) -> Result<PathBuf, Box<dyn std::error::Error>> {
        const MAX_BYTES: u64 = 1024 * 1024;
        if !fs::metadata(path)?.is_file() {
            return Err(tr("choose-a-regular-panel-settings-file").into());
        }
        let mut text = String::new();
        fs::File::open(path)?
            .take(MAX_BYTES + 1)
            .read_to_string(&mut text)?;
        if text.len() as u64 > MAX_BYTES {
            return Err(tr("settings-file-exceeds-1-mib").into());
        }
        let keys = KeyFile::new();
        keys.load_from_data(text.trim_start_matches('\u{feff}'), KEY_FILE_FLAGS)?;
        Self::validate_backup(&keys)?;
        let _lock = self.lock_file()?;
        self.reload()?;
        let candidate = Self::with_migrations(self.options.clone(), keys);
        let backup = self.backup()?;
        candidate.save().map_err(|error| {
            tr_format(
                "could-not-write-settings-previous-settings-backup",
                &[
                    ("a1", format!("{}", backup.display())),
                    ("error", format!("{}", error)),
                ],
            )
        })?;
        self.keys
            .load_from_data(&candidate.keys.to_data(), KEY_FILE_FLAGS)?;
        Ok(backup)
    }

    fn validate_backup(keys: &KeyFile) -> Result<(), Box<dyn std::error::Error>> {
        let has = |key| keys.has_key("panel", key).unwrap_or(false);
        if !["layout-version", "layout", "height", "task-width"]
            .into_iter()
            .any(has)
        {
            return Err(tr("the-file-contains-no-labwc-panel-settings").into());
        }
        if has("layout-version") {
            let version = keys.integer("panel", "layout-version")?;
            if !(1..=LAYOUT_VERSION).contains(&version) {
                return Err(tr_format(
                    "unsupported-layout-version",
                    &[("version", format!("{}", version))],
                )
                .into());
            }
        }
        if has("layout") {
            for id in split(keys.string("panel", "layout")?.trim_matches('"')) {
                if !COMPONENTS.iter().any(|(key, _)| *key == id)
                    && !id
                        .strip_prefix("spacer:")
                        .is_some_and(|width| width.parse::<i32>().is_ok())
                {
                    return Err(
                        tr_format("unknown-layout-item", &[("id", format!("{}", id))]).into(),
                    );
                }
            }
        }
        for key in [
            "height",
            "task-width",
            "launcher-icon-size",
            "task-icon-size",
            "indicator-icon-size",
        ] {
            if has(key) {
                keys.integer("panel", key)?;
            }
        }
        Ok(())
    }

    fn backup(&self) -> Result<PathBuf, Box<dyn std::error::Error>> {
        let path = &self.options.path;
        let parent = path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        let stamp = glib::DateTime::now_local()?.format("%Y%m%d-%H%M%S")?;
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        for index in 0..100 {
            let path = parent.join(format!("{name}.before-restore-{stamp}-{index:02}.ini"));
            let result = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path);
            let mut file = match result {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            };
            if let Err(error) = file
                .write_all(self.keys.to_data().as_bytes())
                .and_then(|()| file.sync_all())
            {
                let _ = fs::remove_file(&path);
                return Err(error.into());
            }
            return Ok(path);
        }
        Err(tr("could-not-find-an-available-backup-filename").into())
    }

    pub fn reload(&self) -> Result<(), glib::Error> {
        let saved = Self::load(self.options.clone())?;
        self.keys
            .load_from_data(&saved.keys.to_data(), KEY_FILE_FLAGS)
    }

    fn lock_file(&self) -> std::io::Result<fs::File> {
        let mut filename = self.options.path.as_os_str().to_owned();
        filename.push(".lock");
        let path = PathBuf::from(filename);
        if let Some(parent) = path.parent().filter(|path| !path.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        let file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path)?;
        rustix::fs::flock(&file, rustix::fs::FlockOperation::LockExclusive)?;
        Ok(file)
    }

    pub fn update(&self, edit: impl FnOnce(&Self)) -> Result<(), Box<dyn std::error::Error>> {
        let _lock = self.lock_file()?;
        let candidate = if self.options.path.exists() {
            Self::load(self.options.clone())?
        } else {
            let keys = KeyFile::new();
            keys.load_from_data(&self.keys.to_data(), KEY_FILE_FLAGS)?;
            Self {
                options: self.options.clone(),
                keys,
            }
        };
        edit(&candidate);
        candidate.save()?;
        self.keys
            .load_from_data(&candidate.keys.to_data(), KEY_FILE_FLAGS)?;
        Ok(())
    }

    pub fn save(&self) -> Result<(), Box<dyn std::error::Error>> {
        if let Some(parent) = self
            .options
            .path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
        {
            fs::create_dir_all(parent)?;
        }
        for key in ["background", "hover", "active"] {
            let _ = self.keys.remove_key("panel", key);
        }
        self.keys.save_to_file(&self.options.path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let path =
                env::temp_dir().join(format!("labwc-panel-test-{}", glib::uuid_string_random()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn config(&self) -> Config {
            Config::load(Options {
                settings_window: false,
                path: self.0.join("panel.ini"),
                height: None,
                task_width: None,
            })
            .unwrap()
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_missing_config_uses_the_shipped_defaults() {
        let dir = TestDirectory::new();
        let config = dir.config();
        assert_eq!(config.height(), 44);
        assert!(config.panel_edge() == PanelEdge::Bottom);
        assert_eq!(config.menu_number(MENU_WIDTH), 710);
        assert_eq!(config.get("interface", "language", ""), "en");
        assert_eq!(config.get("desktop", "wallpaper-image", ""), "");
        assert_eq!(config.get("displays", "mirror-target", ""), "");
        assert!(!config.options.path.exists());
    }

    #[test]
    fn panel_edge_round_trips_and_unknown_values_default_to_bottom() {
        let dir = TestDirectory::new();
        let config = dir.config();
        for edge in PanelEdge::ALL {
            config
                .update(|candidate| candidate.keys.set_string("panel", "edge", edge.key()))
                .unwrap();
            assert!(dir.config().panel_edge() == edge);
        }
        config.keys.set_string("panel", "edge", "unknown");
        assert!(config.panel_edge() == PanelEdge::Bottom);
    }

    #[test]
    fn new_tray_indicators_are_added_once_when_upgrading() {
        let dir = TestDirectory::new();
        let path = dir.0.join("panel.ini");
        fs::write(
            &path,
            "[panel]\nlayout-version=7\nlayout=menu, tasks, tray, clock\n[tray]\nitems=clock\n",
        )
        .unwrap();
        let config = dir.config();
        assert_eq!(
            config.layout(),
            [
                "menu",
                "tasks",
                "displays",
                "notifications",
                "locking",
                "tray",
                "clock"
            ]
        );
        assert_eq!(config.tray_items(), ["clock", "locking"]);
        config
            .update(|candidate| {
                candidate
                    .keys
                    .set_string("panel", "layout", "menu, tasks, tray, clock");
            })
            .unwrap();
        assert_eq!(dir.config().layout(), ["menu", "tasks", "tray", "clock"]);
    }

    #[test]
    fn restore_replaces_settings_and_keeps_a_reusable_copy() {
        let dir = TestDirectory::new();
        let config = dir.config();
        config.keys.set_integer("panel", "height", 48);
        config
            .keys
            .set_string("menu-pinned", "items", "old.desktop");
        let export = dir.0.join("export.ini");
        config.export(&export).unwrap();

        config
            .update(|candidate| {
                candidate.keys.set_integer("panel", "height", 64);
                candidate
                    .keys
                    .set_string("menu-pinned", "items", "new.desktop");
            })
            .unwrap();

        let backup = config.restore_from(&export).unwrap();
        assert_eq!(config.pinned(), ["old.desktop"]);
        assert_eq!(dir.config().height(), 48);

        let backup_again = config.restore_from(&backup).unwrap();
        assert_ne!(backup, backup_again);
        assert_eq!(config.pinned(), ["new.desktop"]);
        assert_eq!(dir.config().height(), 64);
    }

    #[test]
    fn custom_folder_survives_export_and_restore_with_its_menu_order() {
        let dir = TestDirectory::new();
        let config = dir.config();
        let location = PathBuf::from("/tmp/Работа, документы");
        let folder = CustomPlace::new(location.clone(), "Работа", "folder-symbolic");
        let order = format!("home, {}, settings", folder.id);
        config
            .update(|candidate| {
                candidate.set_custom_places(std::slice::from_ref(&folder));
                candidate.keys.set_string("menu", "places", &order);
            })
            .unwrap();
        let exported = dir.0.join("export.ini");
        config.export(&exported).unwrap();
        config
            .update(|candidate| candidate.set_custom_places(&[]))
            .unwrap();
        assert_eq!(config.menu_places(&[]), ["home", "settings"]);
        config.restore_from(&exported).unwrap();
        let restored = config.custom_places();
        assert_eq!(restored.as_slice(), std::slice::from_ref(&folder));
        assert_eq!(restored[0].path, location);
        assert_eq!(
            config.menu_places(&restored),
            ["home", &folder.id, "settings"]
        );
    }

    #[test]
    fn invalid_file_does_not_change_the_active_configuration() {
        let dir = TestDirectory::new();
        let config = dir.config();
        config.save().unwrap();
        let original = fs::read(&config.options.path).unwrap();
        let file = dir.0.join("invalid.ini");
        for data in [
            "[Settings]\ngtk-font-name=Sans 12\n",
            "[panel]\nlayout=unknown\n",
            "[panel]\nlayout-version=999\n",
            "[panel]\nheight=bla\n",
            "[panel\n",
        ] {
            fs::write(&file, data).unwrap();
            assert!(config.restore_from(&file).is_err());
            assert_eq!(fs::read(&config.options.path).unwrap(), original);
        }
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
        assert!(config.export(&config.options.path).is_err());
    }
}
