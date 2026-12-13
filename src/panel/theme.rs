use super::{config::Config, theme_studio};
use crate::panel::i18n::{message as tr_format, text as tr};
use gtk::{gdk, gio, glib, prelude::*};
use std::{
    env, fs,
    path::{Path, PathBuf},
    rc::Rc,
};

// Panel roles must remain above the GTK palette providers installed by Theme Studio.
pub(super) const PANEL_ROLE_PRIORITY: u32 = gtk::STYLE_PROVIDER_PRIORITY_USER + 4;

const GTK_GROUP: &str = "Settings";
const DARK_KEY: &str = "gtk-application-prefer-dark-theme";
const GROUP: &str = "theme";
const MODE_KEY: &str = "mode";

pub(super) fn saved_mode(config: &Config) -> Option<bool> {
    match config.get(GROUP, MODE_KEY, "").as_str() {
        "dark" => Some(true),
        "light" => Some(false),
        _ => None,
    }
}

pub fn watch_panel_variant(window: &gtk::Window) {
    let settings = gtk::Settings::default().expect("GTK has been initialized");
    let forced = match env::var("GTK_THEME")
        .ok()
        .as_deref()
        .and_then(|theme| theme.rsplit_once(':'))
    {
        Some((_, "dark")) => Some(true),
        Some((_, "light")) => Some(false),
        _ => None,
    };
    let window = window.downgrade();
    let update = move |settings: &gtk::Settings| {
        if let Some(window) = window.upgrade() {
            let dark = forced.unwrap_or_else(|| {
                settings.is_gtk_application_prefer_dark_theme()
                    || settings
                        .gtk_theme_name()
                        .is_some_and(|name| name.ends_with("-dark"))
            });
            if dark {
                window.add_css_class("dark");
            } else {
                window.remove_css_class("dark");
            }
        }
    };
    update(&settings);
    settings.connect_gtk_theme_name_notify(update.clone());
    settings.connect_gtk_application_prefer_dark_theme_notify(update);
}

pub fn install_accents(window: &gtk::Window) {
    let provider = gtk::CssProvider::new();
    // The panel role and task-icon providers refine these defaults.
    gtk::style_context_add_provider_for_display(
        &WidgetExt::display(window),
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    let dark = std::cell::Cell::new(None);
    let update = move |window: &gtk::Window| {
        let is_dark = window.has_css_class("dark");
        if dark.replace(Some(is_dark)) == Some(is_dark) {
            return;
        }
        // The neutral states follow the GTK surfaces and foreground of the current theme.
        let colors = if is_dark {
            r#"
            @define-color panel_hover shade(@theme_bg_color, 0.56);
            @define-color panel_active shade(@theme_bg_color, 0.42);
            @define-color panel_pressed shade(@theme_bg_color, 0.31);
            @define-color panel_focus mix(@theme_bg_color, @theme_fg_color, 0.52);
            @define-color panel_selected_text mix(@theme_bg_color, @theme_fg_color, 0.30);
            "#
        } else {
            r#"
            @define-color panel_hover mix(@theme_bg_color, @theme_fg_color, 0.10);
            @define-color panel_active mix(@theme_bg_color, @theme_fg_color, 0.18);
            @define-color panel_pressed mix(@theme_bg_color, @theme_fg_color, 0.25);
            @define-color panel_focus mix(@theme_bg_color, @theme_fg_color, 0.56);
            @define-color panel_selected_text mix(@theme_bg_color, @theme_fg_color, 0.25);
            "#
        };
        provider.load_from_data(&[colors, include_str!("accents.css")].concat());
    };
    update(window);
    window.connect_notify_local(Some("css-classes"), move |window, _| update(window));
}

pub fn restore(config: &Config, window: &gtk::Window) {
    theme_studio::refresh_menu_colors(config);
    let gtk = gtk::Settings::default().expect("GTK has been initialized");
    if let Some(profile) = theme_studio::Profile::from_config(config) {
        profile.load_panel();
    } else if let Some(dark) = saved_mode(config) {
        for issue in apply(&gtk, window, dark) {
            eprintln!(
                "{}",
                tr_format("panel-theme", &[("issue", format!("{}", issue))])
            );
        }
    } else {
        // Keep the selected theme family and use its dark variant on first run.
        gtk.set_gtk_application_prefer_dark_theme(true);
    }
}

pub fn read_settings_theme(config: &Config) {
    if let Some(profile) = theme_studio::Profile::from_config(config) {
        profile.load_panel();
    } else if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_application_prefer_dark_theme(saved_mode(config).unwrap_or(true));
    }
}

pub fn external_settings(config: &Config) {
    theme_studio::refresh_font();
    theme_studio::refresh_menu_colors(config);
    if let Some(profile) = theme_studio::Profile::from_config(config) {
        profile.load_panel_with_reload(true);
    } else {
        read_settings_theme(config);
    }
    theme_studio::reload_interface();
}

pub fn button(height: i32, config: Rc<Config>, changed: impl Fn(bool) + 'static) -> gtk::Button {
    let button = super::popup_button(None);
    button.add_css_class("system-module");
    button.set_size_request(height, -1);
    let image = super::panel_icon(height, 24);
    button.set_child(Some(&image));

    let gtk = gtk::Settings::default().expect("GTK has been initialized");
    update_button(&button, &image, saved_mode(&config).unwrap_or(true), &[]);
    button.connect_clicked(move |button| {
        let next = !saved_mode(&config).unwrap_or(true);
        if let Some(mut profile) = theme_studio::Profile::from_config(&config) {
            profile.dark = next;
            match profile.apply(&config) {
                Ok(message) => {
                    let notes = message
                        .lines()
                        .skip(1)
                        .map(str::to_owned)
                        .collect::<Vec<_>>();
                    update_button(button, &image, next, &notes);
                    changed(next);
                }
                Err(error) => {
                    update_button(button, &image, !next, &[error.to_string()]);
                    eprintln!(
                        "{}",
                        tr_format("panel-theme-2", &[("error", format!("{}", error))])
                    );
                }
            }
            return;
        }
        let mut issues = apply(&gtk, button, next);
        let value = if next { "dark" } else { "light" };
        if let Err(error) = config.update(|candidate| {
            candidate.keys.set_string(GROUP, MODE_KEY, value);
        }) {
            issues.push(tr_format(
                "could-not-save-your-choice-to-panel-ini",
                &[("error", format!("{}", error))],
            ));
        } else {
            changed(next);
        }
        update_button(button, &image, next, &issues);
        for issue in issues {
            eprintln!(
                "{}",
                tr_format("panel-theme", &[("issue", format!("{}", issue))])
            );
        }
    });
    button
}

fn update_button(button: &gtk::Button, image: &gtk::Image, dark: bool, issues: &[String]) {
    let (icon, action) = if dark {
        ("weather-clear-symbolic", tr("switch-to-light-theme"))
    } else {
        ("weather-clear-night-symbolic", tr("switch-to-dark-theme"))
    };
    image.set_icon_name(Some(icon));
    let mut tooltip = action.to_owned();
    for issue in issues {
        tooltip.push('\n');
        tooltip.push_str(issue);
    }
    button.set_tooltip_text(Some(&tooltip));
    button.update_property(&[gtk::accessible::Property::Label(action)]);
}

fn apply(gtk: &gtk::Settings, widget: &impl IsA<gtk::Widget>, dark: bool) -> Vec<String> {
    let config = glib::user_config_dir();
    let mut issues = Vec::new();
    for toolkit in ["gtk-3.0", "gtk-4.0"] {
        let path = config.join(toolkit).join("settings.ini");
        if let Err(error) = update_ini(&path, |keys| {
            keys.set_string(GTK_GROUP, "gtk-theme-name", "Adwaita");
            keys.set_boolean(GTK_GROUP, DARK_KEY, dark);
        }) {
            issues.push(format!("{toolkit} · {error}"));
        }
    }
    if let Some(schema) = gio::SettingsSchemaSource::default()
        .and_then(|schemas| schemas.lookup("org.gnome.desktop.interface", true))
    {
        let settings = gio::Settings::new_full(&schema, gio::SettingsBackend::NONE, None);
        for (key, value) in [
            ("gtk-theme", "Adwaita"),
            ("color-scheme", if dark { "prefer-dark" } else { "default" }),
        ] {
            if schema.has_key(key)
                && settings.string(key) != value
                && let Err(error) = settings.set_string(key, value)
            {
                issues.push(format!("GTK · {key} · {error}"));
            }
        }
        gio::Settings::sync();
    }
    gtk.set_gtk_theme_name(Some("Adwaita"));
    gtk.set_gtk_application_prefer_dark_theme(dark);
    if env::var_os("GTK_THEME").is_some_and(|theme| !theme.is_empty()) {
        issues.push(tr("gtk-gtk-theme-may-override-the-theme").into());
    }

    let palette = if dark { "darker.conf" } else { "simple.conf" };
    let platform = env::var("QT_QPA_PLATFORMTHEME").unwrap_or_default();
    for (plugin, label) in [("qt5ct", "Qt 5"), ("qt6ct", "Qt 6")] {
        let Some(palette) = find_palette(plugin, palette) else {
            issues.push(tr_format(
                "palette-not-found",
                &[
                    ("label", format!("{}", label)),
                    ("plugin", format!("{}", plugin)),
                ],
            ));
            continue;
        };
        let path = config.join(plugin).join(format!("{plugin}.conf"));
        if let Err(error) = update_ini(&path, |keys| {
            keys.set_boolean("Appearance", "custom_palette", true);
            keys.set_string(
                "Appearance",
                "color_scheme_path",
                &palette.to_string_lossy(),
            );
        }) {
            issues.push(format!("{label} · {error}"));
        } else if !platform.split(':').any(|key| key == plugin) {
            issues.push(tr_format(
                "qt-qpa-platformtheme-must-be-set-to-to-apply",
                &[
                    ("label", format!("{}", label)),
                    ("plugin", format!("{}", plugin)),
                ],
            ));
        }
    }
    if let Err(error) = sync_labwc(&config, widget, dark) {
        issues.push(format!("labwc · {error}"));
    }
    issues
}

pub(super) const THEME_BEGIN: &str = "# BEGIN labwc-panel GTK titlebar";
pub(super) const THEME_END: &str = "# END labwc-panel GTK titlebar";

fn sync_labwc(
    config: &Path,
    widget: &impl IsA<gtk::Widget>,
    dark: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let (pid, path) = labwc_destination(config)?;
    let Some(pid) = pid else { return Ok(()) };
    let path = match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_symlink() => path.canonicalize()?,
        Ok(_) => path,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => path,
        Err(error) => return Err(error.into()),
    };
    let previous = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.into()),
    };
    // Symbolic colors are available through StyleContext on GTK 4.10.
    #[allow(deprecated)]
    let context = widget.style_context();
    #[allow(deprecated)]
    let color = |name, fallback| {
        context
            .lookup_color(name)
            .unwrap_or_else(|| gdk::RGBA::parse(fallback).expect("valid fallback color"))
    };
    let bg = color(
        "headerbar_bg_color",
        if dark { "#303030" } else { "#ebebeb" },
    );
    let inactive = color(
        "headerbar_backdrop_color",
        if dark { "#242424" } else { "#fafafa" },
    );
    let fg = color(
        "headerbar_fg_color",
        if dark { "#ffffff" } else { "#2e3436" },
    );
    let inactive_fg = |blend: f32| {
        gdk::RGBA::new(
            blend * fg.red() + (1.0 - blend) * inactive.red(),
            blend * fg.green() + (1.0 - blend) * inactive.green(),
            blend * fg.blue() + (1.0 - blend) * inactive.blue(),
            1.0,
        )
    };
    let mut content = previous.clone();
    if let Some(start) = content.find(THEME_BEGIN) {
        let end = content[start..]
            .find(THEME_END)
            .ok_or(tr("invalid-color-section-in-themerc-override"))?;
        let end = start + end + THEME_END.len();
        let end = end + usize::from(content.as_bytes().get(end) == Some(&b'\n'));
        content.replace_range(start..end, "");
    }
    if !content.is_empty() && !content.ends_with('\n') {
        content.push('\n');
    }
    content.push_str(THEME_BEGIN);
    content.push('\n');
    for (state, background, foreground) in [
        ("active", bg, fg),
        ("inactive", inactive, inactive_fg(0.75)),
    ] {
        for (key, color) in [
            ("title.bg.color", background),
            ("label.text.color", foreground),
            ("button.unpressed.image.color", foreground),
        ] {
            use std::fmt::Write;
            let channel = |value: f32| (value * 255.0).round() as u8;
            writeln!(
                content,
                "window.{state}.{key}: #{:02x}{:02x}{:02x}",
                channel(color.red()),
                channel(color.green()),
                channel(color.blue())
            )?;
        }
    }
    content.push_str(THEME_END);
    content.push('\n');
    if content == previous {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    glib::file_set_contents(&path, content.as_bytes())?;
    reload_labwc(pid)?;
    Ok(())
}

struct LabwcPaths {
    pid: Option<i32>,
    directory: PathBuf,
    rc_override: Option<PathBuf>,
    inherit_system: bool,
}

pub(super) fn labwc_destination(
    config: &Path,
) -> Result<(Option<i32>, PathBuf), Box<dyn std::error::Error>> {
    let paths = labwc_paths(config)?;
    Ok((paths.pid, paths.directory.join("themerc-override")))
}

pub(super) fn labwc_font_destination(
    config: &Path,
) -> Result<(Option<i32>, PathBuf, bool), Box<dyn std::error::Error>> {
    let paths = labwc_paths(config)?;
    let path = paths.rc_override.unwrap_or_else(|| paths.directory.join("rc.xml"));
    Ok((paths.pid, path, paths.inherit_system))
}

fn labwc_paths(
    config: &Path,
) -> Result<LabwcPaths, Box<dyn std::error::Error>> {
    let Some(pid) = env::var("LABWC_PID")
        .ok()
        .and_then(|value| value.parse::<i32>().ok())
        .filter(|&pid| pid > 1)
    else {
        return Ok(LabwcPaths {
            pid: None,
            directory: config.join("labwc"),
            rc_override: None,
            inherit_system: true,
        });
    };
    let process = PathBuf::from(format!("/proc/{pid}"));
    let executable = process.join("exe");
    let comm = process.join("comm");
    // Linux may hide exe for a non-dumpable compositor even in the same user session.
    let is_labwc = match fs::read_link(&executable) {
        Ok(path) => path.file_name() == Some(std::ffi::OsStr::new("labwc")),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            fs::read_to_string(&comm)
                .map_err(|error| {
                    tr_format(
                        "could-not-read",
                        &[
                            ("a1", format!("{}", comm.display())),
                            ("error", format!("{}", error)),
                        ],
                    )
                })?
                .trim()
                == "labwc"
        }
        Err(error) => {
            return Err(tr_format(
                "could-not-read",
                &[
                    ("a1", format!("{}", executable.display())),
                    ("error", format!("{}", error)),
                ],
            )
            .into());
        }
    };
    if !is_labwc {
        return Err(tr_format(
            "labwc-pid-does-not-identify-a-labwc-process",
            &[("pid", format!("{}", pid))],
        )
        .into());
    }
    let command = process.join("cmdline");
    let args = fs::read(&command).map_err(|error| {
        tr_format(
            "could-not-read",
            &[
                ("a1", format!("{}", command.display())),
                ("error", format!("{}", error)),
            ],
        )
    })?;
    let custom_dir = config_argument(&args, b"-C", b"--config-dir");
    let custom_rc = config_argument(&args, b"-c", b"--config");
    let merge = args.split(|byte| *byte == 0).skip(1).any(|arg| {
        matches!(arg, b"-m" | b"--merge-config")
    });
    let absolute = |path: PathBuf| {
        if path.is_absolute() {
            return Ok(path);
        }
        let cwd = process.join("cwd");
        fs::read_link(&cwd)
            .map(|cwd| cwd.join(path))
            .map_err(|error| tr_format(
                "could-not-read",
                &[
                    ("a1", format!("{}", cwd.display())),
                    ("error", format!("{}", error)),
                ],
            ))
    };
    let inherit_system = custom_dir.is_none() && custom_rc.is_none() && !merge;
    Ok(LabwcPaths {
        pid: Some(pid),
        directory: custom_dir.map(absolute).transpose()?.unwrap_or_else(|| config.join("labwc")),
        rc_override: custom_rc.map(absolute).transpose()?,
        inherit_system,
    })
}

pub(super) fn reload_labwc(pid: i32) -> Result<(), rustix::io::Errno> {
    use rustix::process::{Pid, Signal, kill_process};
    kill_process(Pid::from_raw(pid).expect("positive labwc PID"), Signal::HUP)
}

fn config_argument(cmdline: &[u8], short: &[u8], long: &[u8]) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut args = cmdline.split(|byte| *byte == 0).skip(1);
    while let Some(arg) = args.next() {
        let path = if arg == short || arg == long {
            args.next()
        } else {
            arg.strip_prefix(long)
                .and_then(|suffix| suffix.strip_prefix(b"="))
                .or_else(|| arg.strip_prefix(short))
        };
        if let Some(path) = path.filter(|path| !path.is_empty()) {
            return Some(PathBuf::from(std::ffi::OsStr::from_bytes(path)));
        }
    }
    None
}

fn find_palette(plugin: &str, name: &str) -> Option<PathBuf> {
    glib::system_data_dirs()
        .iter()
        .map(|dir| dir.join(plugin).join("colors").join(name))
        .find(|file| file.is_file())
}

fn update_ini(
    path: &Path,
    edit: impl FnOnce(&glib::KeyFile),
) -> Result<(), Box<dyn std::error::Error>> {
    let path = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_symlink() => path.canonicalize()?,
        Ok(_) => path.to_owned(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => path.to_owned(),
        Err(error) => return Err(error.into()),
    };
    let keys = glib::KeyFile::new();
    if path.exists() {
        keys.load_from_file(
            &path,
            glib::KeyFileFlags::KEEP_COMMENTS | glib::KeyFileFlags::KEEP_TRANSLATIONS,
        )?;
    }
    let previous = keys.to_data();
    edit(&keys);
    if keys.to_data() == previous {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    keys.save_to_file(path)?;
    Ok(())
}
