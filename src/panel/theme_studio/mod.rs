use crate::panel::i18n::{message as tr_format, text as tr};
mod catalog;
mod css;
mod font;
mod font_xml;
mod interface_css;
mod menu_colors;
mod page;
mod qt;
mod transaction;

pub(super) use menu_colors::{
    receive_preview as preview_menu_colors, refresh as refresh_menu_colors,
};
pub(super) use font::refresh as refresh_font;
pub use page::add_page;

use super::{config::Config, theme};
use gtk::{gdk, gio, glib, prelude::*};
use std::{
    cell::{Cell, OnceCell},
    env, fs, io,
    path::{Path, PathBuf},
};

const GROUP: &str = "theme";
const BEGIN: &str = "# BEGIN labwc-theme-studio colors";
const END: &str = "# END labwc-theme-studio colors";
const TARGETS: [&str; 5] = ["GTK 3", "GTK 4", "Qt 5", "Qt 6", "labwc"];
type Error = Box<dyn std::error::Error>;

struct Palette {
    background: &'static str,
    foreground: &'static str,
    accent: &'static str,
}

struct Variant {
    colors: Palette,
    qt5: &'static str,
    qt6: &'static str,
    labwc: &'static str,
}

struct Theme {
    id: &'static str,
    name: &'static str,
    dark: Variant,
    light: Variant,
}

impl Theme {
    fn title(&self) -> &'static str {
        if self.is_default() {
            tr("default")
        } else {
            self.name
        }
    }

    fn is_default(&self) -> bool {
        self.id == catalog::ADWAITA_ID
    }

    fn variant(&self, dark: bool) -> &Variant {
        if dark { &self.dark } else { &self.light }
    }
}

#[derive(Clone, Copy)]
pub struct Profile {
    index: usize,
    pub dark: bool,
    targets: [bool; 5],
}

impl Profile {
    pub fn from_config(config: &Config) -> Option<Self> {
        let id = config.get(GROUP, "studio-theme", "");
        let index = catalog::THEMES.iter().position(|theme| theme.id == id)?;
        let flags = config.keys.integer(GROUP, "studio-targets").unwrap_or(31);
        let targets = std::array::from_fn(|i| flags & (1 << i) != 0);
        Some(Self {
            index,
            dark: theme::saved_mode(config).unwrap_or(true),
            targets,
        })
    }

    pub fn load_panel(&self) {
        self.load_panel_with_reload(false);
    }

    pub(super) fn load_panel_with_reload(&self, applied: bool) {
        if self.targets[1] {
            refresh_gtk4(self.dark, catalog::THEMES[self.index].is_default(), applied);
        } else {
            let keys = glib::KeyFile::new();
            if keys
                .load_from_file(
                    glib::user_config_dir().join("gtk-4.0/settings.ini"),
                    glib::KeyFileFlags::NONE,
                )
                .is_ok()
                && let Some(settings) = gtk::Settings::default()
            {
                settings.set_gtk_application_prefer_dark_theme(
                    keys.boolean("Settings", "gtk-application-prefer-dark-theme")
                        .unwrap_or(false),
                );
            }
        }
    }

    pub fn apply(self, config: &Config) -> Result<String, Error> {
        if !self.targets.into_iter().any(|target| target) {
            return Err(tr("choose-at-least-one-component").into());
        }
        let config_dir = glib::user_config_dir();
        let theme = &catalog::THEMES[self.index];
        let variant = theme.variant(self.dark);
        let mut changes = changes_for(&config_dir, theme, variant, self, &config.keys)?;
        let mut labwc_pid = None;
        let mut labwc_change = None;
        let mut labwc_error = None;
        if self.targets[4] {
            match prepare_labwc(&config_dir, variant) {
                Ok((pid, change)) => {
                    labwc_pid = pid;
                    if changes.is_empty() {
                        changes.push(change);
                    } else {
                        labwc_change = Some(change);
                    }
                }
                Err(error) if changes.is_empty() => return Err(error),
                Err(error) => labwc_error = Some(error),
            }
        }
        let optional_error = transaction::install(
            &changes,
            labwc_change.as_ref(),
            &config.options.path,
            || {
                config.update(|candidate| {
                    candidate.keys.set_string(GROUP, "studio-theme", theme.id);
                    candidate.keys.set_string(
                        GROUP,
                        "mode",
                        if self.dark { "dark" } else { "light" },
                    );
                    let targets = self
                        .targets
                        .iter()
                        .enumerate()
                        .fold(0, |mask, (i, enabled)| mask | (i32::from(*enabled) << i));
                    candidate.keys.set_integer(GROUP, "studio-targets", targets);
                })
            },
        )?;
        let labwc_error = labwc_error.or(optional_error);
        let mut notes = Vec::new();
        if self.targets[1] {
            refresh_gtk4(self.dark, theme.is_default(), true);
        }
        if ((self.targets[0] && self.targets[1]) || (theme.is_default() && self.targets[1]))
            && let Err(error) = desktop_preference(self.dark, theme.is_default() && self.targets[0])
        {
            notes.push(tr_format(
                "session-color-preference",
                &[("error", format!("{}", error))],
            ));
        }
        if self.targets[0] || self.targets[1] {
            notes.push(tr("open-gtk-applications-may-need-to-restart-to-load").into());
            if theme.is_default() && env::var_os("GTK_THEME").is_some_and(|name| !name.is_empty()) {
                notes.push(tr("gtk-theme-may-override-the-default-gtk-theme").into());
            }
        }
        if self.targets[2] || self.targets[3] {
            notes.push(tr("open-qt-applications-may-need-to-restart").into());
            let platform = env::var("QT_QPA_PLATFORMTHEME").unwrap_or_default();
            let missing = [(2, "qt5ct"), (3, "qt6ct")]
                .into_iter()
                .filter(|(i, name)| {
                    self.targets[*i] && !platform.split(':').any(|value| value == *name)
                })
                .map(|(_, name)| name)
                .collect::<Vec<_>>();
            if !missing.is_empty() {
                notes.push(tr_format(
                    "for-qt-check-qt-qpa-platformtheme",
                    &[("a1", format!("{}", missing.join(", ")))],
                ));
            }
        }
        let mut applied_targets = self.targets;
        if let Some(error) = labwc_error {
            applied_targets[4] = false;
            notes.insert(
                0,
                tr_format(
                    "could-not-apply-the-labwc-theme",
                    &[("error", format!("{}", error))],
                ),
            );
        } else if self.targets[4] {
            if let Some(pid) = labwc_pid {
                if let Err(error) = theme::reload_labwc(pid) {
                    notes.push(tr_format(
                        "could-not-reload-the-labwc-theme",
                        &[("error", format!("{}", error))],
                    ));
                }
            } else {
                notes.push(tr("labwc-theme-saved-it-will-be-loaded-at-the").into());
            }
        }
        let applied = TARGETS
            .iter()
            .zip(applied_targets)
            .filter_map(|(name, selected)| selected.then_some(*name))
            .collect::<Vec<_>>()
            .join(", ");
        let mut lines = vec![tr_format(
            "theme-applied",
            &[
                ("a1", theme.title().to_owned()),
                ("applied", format!("{}", applied)),
            ],
        )];
        lines.extend(notes);
        Ok(lines.join("\n"))
    }
}

thread_local! {
    static LIVE_CSS: OnceCell<gtk::CssProvider> = const { OnceCell::new() };
    static PANEL_ACCENT_CSS: OnceCell<gtk::CssProvider> = const { OnceCell::new() };
    static STARTUP_CSS: OnceCell<StartupCss> = const { OnceCell::new() };
}

pub(super) fn panel_accent(config: &Config) -> Option<gdk::RGBA> {
    gdk::RGBA::parse(config.get("panel", "accent-color", ""))
        .ok()
        .filter(|color| color.alpha() == 1.0)
}

pub(super) fn refresh_panel_accent(config: &Config) {
    let Some(display) = gdk::Display::default() else {
        return;
    };
    PANEL_ACCENT_CSS.with(|cell| {
        let Some(color) = panel_accent(config) else {
            if let Some(provider) = cell.get() {
                provider.load_from_data("");
            }
            return;
        };
        let provider = cell.get_or_init(|| {
            let provider = gtk::CssProvider::new();
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                theme::PANEL_ROLE_PRIORITY + 3,
            );
            provider
        });
        let channel = |value: f32| (value * 255.0).round() as u8;
        let background = format!(
            "#{:02x}{:02x}{:02x}",
            channel(color.red()),
            channel(color.green()),
            channel(color.blue()),
        );
        let foreground = css::accent_foreground(&background);
        let mut style = format!(
            "@define-color studio_selected_bg {background};\n\
             @define-color studio_selected_fg {foreground};\n\
             @define-color theme_selected_bg_color @studio_selected_bg;\n\
             @define-color theme_selected_fg_color @studio_selected_fg;\n\
             @define-color accent_bg_color @studio_selected_bg;\n\
             @define-color accent_fg_color @studio_selected_fg;\n\
             @define-color accent_color mix(@studio_selected_bg, @theme_fg_color, 0.6);\n"
        );
        if gtk::minor_version() >= 16 {
            style.push_str(
                ":root { --accent-bg-color: @studio_selected_bg;\
                         --accent-fg-color: @studio_selected_fg;\
                         --accent-color: @accent_color; }\n",
            );
        }
        style.push_str(include_str!("accent.css"));
        provider.load_from_data(&style);
    });
}

struct StartupCss {
    panel_layout: gtk::CssProvider,
    stock_theme: gtk::CssProvider,
    loaded_user_rules: bool,
    replaced_user_css: Cell<bool>,
}

pub(super) fn remember_startup_css(panel_layout: &gtk::CssProvider) {
    let path = glib::user_config_dir().join("gtk-4.0/gtk.css");
    let loaded_user_rules = fs::read_to_string(path).is_ok_and(|css| css.contains(['{', '@']));
    STARTUP_CSS.with(|cell| {
        let _ = cell.set(StartupCss {
            panel_layout: panel_layout.clone(),
            stock_theme: gtk::CssProvider::new(),
            loaded_user_rules,
            replaced_user_css: Cell::new(false),
        });
    });
}

fn refresh_gtk4(dark: bool, reset: bool, applied: bool) {
    let gtk_settings = gtk::Settings::default();
    if let Some(settings) = &gtk_settings {
        if reset {
            settings.set_gtk_theme_name(Some("Adwaita"));
        }
        settings.set_gtk_application_prefer_dark_theme(dark);
    }
    if let Some(display) = gdk::Display::default() {
        let path = glib::user_config_dir().join("gtk-4.0/gtk.css");
        STARTUP_CSS.with(|cell| {
            let Some(startup) = cell.get().filter(|startup| startup.loaded_user_rules) else {
                return;
            };
            if applied && !startup.replaced_user_css.replace(true) {
                // GTK retains its startup user CSS. Mask it with the toolkit theme
                // so removed declarations (including the old accent) stop applying.
                gtk::style_context_add_provider_for_display(
                    &display,
                    &startup.stock_theme,
                    gtk::STYLE_PROVIDER_PRIORITY_USER + 1,
                );
                gtk::style_context_remove_provider_for_display(&display, &startup.panel_layout);
                gtk::style_context_add_provider_for_display(
                    &display,
                    &startup.panel_layout,
                    gtk::STYLE_PROVIDER_PRIORITY_USER + 3,
                );
            }
            if startup.replaced_user_css.get() {
                let name = gtk_settings
                    .as_ref()
                    .and_then(gtk::Settings::gtk_theme_name);
                startup
                    .stock_theme
                    .load_named(name.as_deref().unwrap_or("Adwaita"), dark.then_some("dark"));
            }
        });
        LIVE_CSS.with(|cell| {
            let provider = cell.get_or_init(|| {
                let provider = gtk::CssProvider::new();
                gtk::style_context_add_provider_for_display(
                    &display,
                    &provider,
                    gtk::STYLE_PROVIDER_PRIORITY_USER + 2,
                );
                provider
            });
            if path.is_file() {
                provider.load_from_path(path);
            } else {
                provider.load_from_data("");
            }
        });
    }
}

pub(super) fn reload_interface() {
    if let Some(settings) = gtk::Settings::default() {
        refresh_gtk4(settings.is_gtk_application_prefer_dark_theme(), false, true);
    }
}

fn desktop_preference(dark: bool, reset_theme: bool) -> Result<(), glib::BoolError> {
    if let Some(schema) = gio::SettingsSchemaSource::default()
        .and_then(|source| source.lookup("org.gnome.desktop.interface", true))
    {
        let settings = gio::Settings::new_full(&schema, gio::SettingsBackend::NONE, None);
        let value = if dark { "prefer-dark" } else { "default" };
        if reset_theme && schema.has_key("gtk-theme") {
            settings.set_string("gtk-theme", "Adwaita")?;
        }
        if schema.has_key("color-scheme") && settings.string("color-scheme") != value {
            settings.set_string("color-scheme", value)?;
        }
        gio::Settings::sync();
    }
    Ok(())
}

fn path_error(action: &str, path: &Path, error: impl std::fmt::Display) -> Error {
    format!("{action} «{}» · {error}", path.display()).into()
}

fn read_text(path: &Path) -> io::Result<String> {
    match fs::read_to_string(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        result => result,
    }
}

fn ini(path: &Path, edit: impl FnOnce(&glib::KeyFile)) -> Result<String, Error> {
    let keys = glib::KeyFile::new();
    let existing =
        read_text(path).map_err(|error| path_error(tr("could-not-read-2"), path, error))?;
    if !existing.trim().is_empty() {
        keys.load_from_data(
            &existing,
            glib::KeyFileFlags::KEEP_COMMENTS | glib::KeyFileFlags::KEEP_TRANSLATIONS,
        )
        .map_err(|error| path_error(tr("could-not-parse-settings"), path, error))?;
    }
    edit(&keys);
    Ok(keys.to_data().into())
}

type FileChange = (PathBuf, String);

fn changes_for(
    config: &Path,
    theme: &Theme,
    variant: &Variant,
    profile: Profile,
    keys: &glib::KeyFile,
) -> Result<Vec<FileChange>, Error> {
    let mut files = Vec::new();
    for (index, name) in [(0, "gtk-3.0"), (1, "gtk-4.0")] {
        if !profile.targets[index] {
            continue;
        }
        let directory = config.join(name);
        let mut css = if theme.is_default() {
            String::new()
        } else {
            css::stylesheet(&variant.colors, index == 1, gtk::minor_version())
        };
        let css_path = directory.join("gtk.css");
        font::carry_css(&css_path, &mut css)?;
        let colors = menu_colors::for_gtk(keys, index == 1);
        files.push((css_path, interface_css::with_colors(css, &colors)?));
        let path = directory.join("settings.ini");
        let text = ini(&path, |keys| {
            if theme.is_default() {
                keys.set_string("Settings", "gtk-theme-name", "Adwaita");
            }
            keys.set_boolean(
                "Settings",
                "gtk-application-prefer-dark-theme",
                profile.dark,
            )
        })?;
        files.push((path, text));
    }
    for (index, plugin, palette) in [(2, "qt5ct", variant.qt5), (3, "qt6ct", variant.qt6)] {
        if !profile.targets[index] {
            continue;
        }
        let directory = config.join(plugin);
        let suffix = if profile.dark { "Dark" } else { "Light" };
        let palette_path = directory
            .join("colors")
            .join(format!("{} {suffix}.conf", theme.name));
        let stylesheet_path = directory.join("qss/labwc-panel-controls.qss");
        let path = directory.join(format!("{plugin}.conf"));
        let text = ini(&path, |keys| {
            let stylesheets = keys.value("Interface", "stylesheets");
            let current = stylesheets.as_ref().map_or("", |value| value.as_str());
            if let Some(stylesheets) =
                qt::update_stylesheets(current, &stylesheet_path, !theme.is_default())
            {
                if stylesheets.is_empty() {
                    let _ = keys.remove_key("Interface", "stylesheets");
                } else {
                    keys.set_value("Interface", "stylesheets", &stylesheets);
                }
            }
            keys.set_boolean("Appearance", "custom_palette", !theme.is_default());
            if theme.is_default() {
                let _ = keys.remove_key("Appearance", "color_scheme_path");
            } else {
                keys.set_string(
                    "Appearance",
                    "color_scheme_path",
                    &palette_path.to_string_lossy(),
                );
            }
        })?;
        if !theme.is_default() {
            files.push((palette_path, palette.into()));
            files.push((stylesheet_path, qt::stylesheet(&variant.colors)));
        }
        files.push((path, text));
    }
    Ok(files)
}

fn prepare_labwc(config: &Path, variant: &Variant) -> Result<(Option<i32>, FileChange), Error> {
    let (pid, path) = theme::labwc_destination(config)?;
    let mut text =
        read_text(&path).map_err(|error| path_error(tr("could-not-read-2"), &path, error))?;
    for (begin, end) in [(BEGIN, END), (theme::THEME_BEGIN, theme::THEME_END)] {
        strip_block(&mut text, begin, end)
            .map_err(|error| path_error(tr("could-not-update"), &path, error))?;
    }
    if !variant.labwc.is_empty() && !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(variant.labwc);
    Ok((pid, (path, text)))
}

fn strip_block(text: &mut String, begin: &str, end: &str) -> Result<(), Error> {
    if let Some(start) = text.find(begin) {
        let stop = text[start..]
            .find(end)
            .ok_or(tr("the-theme-block-in-themerc-override-is-invalid"))?
            + start
            + end.len();
        let after = stop + usize::from(text.as_bytes().get(stop) == Some(&b'\n'));
        text.replace_range(start..after, "");
    }
    Ok(())
}
