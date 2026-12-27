use super::{Error, font_xml, ini, path_error, qt, read_text, reload_interface, theme, transaction};
use crate::panel::config::Config;
use crate::panel::i18n::{message as tr_format, text as tr};
use gtk::{gio, glib, glib::translate::IntoGlib, pango, prelude::*};
use std::{fs, io, path::Path};

const BEGIN: &str = "/* BEGIN labwc-panel global font */";
const END: &str = "/* END labwc-panel global font */";

pub(super) fn picker() -> gtk::FontDialogButton {
    let dialog = gtk::FontDialog::builder().title(tr("global-font")).modal(true).build();
    let button = gtk::FontDialogButton::new(Some(dialog));
    button.set_level(gtk::FontLevel::Font);
    button.set_use_font(true);
    button.set_use_size(true);
    let current = gtk::Settings::default().and_then(|settings| settings.gtk_font_name());
    button.set_font_desc(&pango::FontDescription::from_string(
        current.as_deref().unwrap_or("Sans 11"),
    ));
    button
}

pub(in crate::panel) fn refresh() {
    let settings = glib::KeyFile::new();
    if settings.load_from_file(
        glib::user_config_dir().join("gtk-4.0/settings.ini"),
        glib::KeyFileFlags::NONE,
    ).is_ok()
        && let Ok(font) = settings.string("Settings", "gtk-font-name")
        && let Some(gtk) = gtk::Settings::default()
    {
        gtk.set_gtk_font_name(Some(font.as_str()));
    }
}

pub(super) fn apply(config: &Config, button: &gtk::FontDialogButton) -> Result<String, Error> {
    let desc = button.font_desc().ok_or(tr("choose-global-font"))?;
    let family = desc.family().ok_or(tr("choose-global-font"))?;
    if family.is_empty() || family.contains(',') || desc.size() <= 0 {
        return Err(tr("choose-global-font").into());
    }

    let gtk_name = desc.to_string();
    let weight = desc.weight().into_glib();
    let stretch = match desc.stretch() {
        pango::Stretch::UltraCondensed => "ultra-condensed",
        pango::Stretch::ExtraCondensed => "extra-condensed",
        pango::Stretch::Condensed => "condensed",
        pango::Stretch::SemiCondensed => "semi-condensed",
        pango::Stretch::SemiExpanded => "semi-expanded",
        pango::Stretch::Expanded => "expanded",
        pango::Stretch::ExtraExpanded => "extra-expanded",
        pango::Stretch::UltraExpanded => "ultra-expanded",
        _ => "normal",
    };
    let (slant, qt_slant) = match desc.style() {
        pango::Style::Italic => ("italic", 1),
        pango::Style::Oblique => ("oblique", 2),
        _ => ("normal", 0),
    };
    let size = f64::from(desc.size()) / f64::from(pango::SCALE);
    let (points, pixels) = if desc.is_size_absolute() {
        (size * 0.75, size.round().max(1.0) as u32)
    } else {
        (size, (size * 4.0 / 3.0).round().max(1.0) as u32)
    };

    let base = glib::user_config_dir();
    let mut changes = Vec::new();
    for dir in super::interface_css::GTK_DIRS {
        let path = base.join(dir).join("settings.ini");
        let updated = ini(&path, |keys| keys.set_string("Settings", "gtk-font-name", &gtk_name))?;
        changes.push((path, updated));
        let path = base.join(dir).join("gtk.css");
        let mut css = read_text(&path).map_err(|e| path_error(tr("could-not-read-2"), &path, e))?;
        if let Some(range) = block(&css)? {
            css.replace_range(range, "");
        }
        // GtkSettings provides family and size. Let controls inherit the chosen face while
        // leaving explicit roles such as bold headings free to override the default.
        let (template, css_weight) = if dir == "gtk-3.0" {
            (
                include_str!("../../../styles/font-gtk3.css"),
                ((weight + 50) / 100 * 100).clamp(100, 900),
            )
        } else {
            (include_str!("../../../styles/font-gtk4.css"), weight.clamp(100, 1000))
        };
        let rules = template
            .replace("$weight", &css_weight.to_string())
            .replace("$slant", slant)
            .replace("$stretch", stretch);
        if !css.is_empty() && !css.ends_with('\n') {
            css.push('\n');
        }
        css.push_str(&format!("{BEGIN}\n{rules}{END}\n"));
        changes.push((path, css));
    }
    for (plugin, qt6) in [("qt5ct", false), ("qt6ct", true)] {
        let path = base.join(plugin).join(format!("{plugin}.conf"));
        let qt_weight = if qt6 { weight.clamp(1, 1000) } else { legacy_weight(weight) };
        let suffix = if qt6 { ",0,0,0,0,0,1" } else { "" };
        let font = format!("{family},{points},-1,5,{qt_weight},{qt_slant},0,0,0,0{suffix}");
        let quoted = format!("\"{}\"", qt::escape_ini_string(&font, true));
        let updated = ini(&path, |keys| keys.set_value("Fonts", "general", &quoted))?;
        changes.push((path, updated));
    }

    let (pid, path, inherit_system) = theme::labwc_font_destination(&base)?;
    let read_rc = |file: &Path| {
        fs::read_to_string(file).map_err(|e| path_error(tr("could-not-read-2"), file, e))
    };
    let previous = match fs::read_to_string(&path) {
        Ok(contents) => contents,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let inherited = inherit_system.then(|| {
                glib::system_config_dirs().iter()
                    .map(|dir| dir.join("labwc/rc.xml"))
                    .find(|candidate| candidate.is_file())
            }).flatten();
            inherited.as_deref().map(read_rc).transpose()?.unwrap_or_default()
        }
        Err(e) => return Err(path_error(tr("could-not-read-2"), &path, e)),
    };
    let updated = font_xml::update(&previous, &family, pixels, slant, labwc_weight(weight))
        .map_err(|e| path_error(tr("could-not-update"), &path, e))?;
    changes.push((path, updated));
    transaction::install(&changes, None, &config.options.path, || Ok(()))?;

    let mut notes = vec![tr("global-font-applied").to_owned()];
    if let Some(schema) = gio::SettingsSchemaSource::default()
        .and_then(|source| source.lookup("org.gnome.desktop.interface", true))
        .filter(|schema| schema.has_key("font-name"))
    {
        let settings = gio::Settings::new_full(&schema, gio::SettingsBackend::NONE, None);
        if settings.string("font-name").as_str() != gtk_name.as_str()
            && let Err(error) = settings.set_string("font-name", &gtk_name)
        {
            notes.push(tr_format("session-font-preference", &[("error", error.to_string())]));
        }
        gio::Settings::sync();
    }
    refresh();
    reload_interface();
    if let Some(pid) = pid {
        if let Err(error) = theme::reload_labwc(pid) {
            notes.push(tr_format("could-not-reload-the-labwc-theme", &[("error", error.to_string())]));
        }
    }
    notes.push(tr("global-font-restart").to_owned());
    Ok(notes.join("\n"))
}

pub(super) fn carry_css(path: &Path, css: &mut String) -> Result<(), Error> {
    let old = read_text(path).map_err(|e| path_error(tr("could-not-read-2"), path, e))?;
    if let Some(range) = block(&old)? {
        if !css.is_empty() && !css.ends_with('\n') {
            css.push('\n');
        }
        css.push_str(&old[range]);
    }
    Ok(())
}

fn block(css: &str) -> Result<Option<std::ops::Range<usize>>, Error> {
    let Some(start) = css.find(BEGIN) else {
        return Ok(None);
    };
    let end = css[start..].find(END).ok_or(tr("invalid-global-font-block"))? + start + END.len();
    let end = end + usize::from(css.as_bytes().get(end) == Some(&b'\n'));
    Ok(Some(start..end))
}

fn legacy_weight(weight: i32) -> i32 {
    match weight {
        ..=150 => 0,
        ..=250 => 12,
        ..=365 => 25,
        ..=450 => 50,
        ..=550 => 57,
        ..=650 => 63,
        ..=750 => 75,
        ..=850 => 81,
        _ => 87,
    }
}

fn labwc_weight(weight: i32) -> &'static str {
    match weight {
        ..=150 => "thin",
        ..=250 => "ultralight",
        ..=325 => "light",
        ..=365 => "semilight",
        ..=390 => "book",
        ..=450 => "normal",
        ..=550 => "medium",
        ..=650 => "semibold",
        ..=750 => "bold",
        ..=850 => "ultrabold",
        ..=950 => "heavy",
        _ => "ultraheavy",
    }
}
