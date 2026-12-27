use super::{Palette, css};
use std::fmt::Write;
use std::path::Path;

pub(super) fn stylesheet(palette: &Palette) -> String {
    include_str!("../../../styles/qt.qss")
        .replace("@button-border@", &mix(palette, 44))
        .replace("@button-fg@", palette.foreground)
        .replace("@accent-bg@", palette.accent)
        .replace("@accent-fg@", css::accent_foreground(palette.accent))
}

fn mix(palette: &Palette, foreground_percent: u16) -> String {
    let mut color = String::from("#");
    for start in [1, 3, 5] {
        let channel = |hex: &str| {
            u16::from_str_radix(&hex[start..start + 2], 16).expect("catalog color must be #rrggbb")
        };
        let value = channel(palette.background) * (100 - foreground_percent)
            + channel(palette.foreground) * foreground_percent;
        write!(color, "{:02x}", (value + 50) / 100).expect("writing to String");
    }
    color
}

// QSettings uses commas between list entries and may quote or escape a path.
pub(super) fn update_stylesheets(value: &str, path: &Path, enabled: bool) -> Option<String> {
    let path = path.to_string_lossy();
    let literal = escape_ini_string(&path, false);
    let managed = escape_ini_string(&path, true);
    let (entries, comment) = stylesheet_entries(value);
    let mut retained = Vec::new();
    let mut was_enabled = false;
    for entry in entries {
        let unquoted = entry.strip_prefix('"').and_then(|s| s.strip_suffix('"'));
        let is_managed = [literal.as_str(), managed.as_str()].iter().any(|encoded| {
            entry == *encoded || unquoted == Some(*encoded)
        });
        if is_managed {
            was_enabled = true;
        } else {
            retained.push(entry);
        }
    }
    if !enabled && !was_enabled {
        return None;
    }
    let quoted = format!("\"{managed}\"");
    if enabled {
        retained.push(&quoted);
    }
    let mut updated = retained.join(", ");
    if !comment.is_empty() {
        updated.push(' ');
        updated.push_str(comment);
    }
    (updated != value).then_some(updated)
}

pub(super) fn escape_ini_string(path: &str, escape_unicode: bool) -> String {
    let mut escaped = String::new();
    let mut after_hex = false;
    for ch in path.chars() {
        let use_hex = (escape_unicode && !ch.is_ascii()) || (after_hex && ch.is_ascii_hexdigit());
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\r' => escaped.push_str("\\r"),
            '\n' => escaped.push_str("\\n"),
            '\t' => escaped.push_str("\\t"),
            _ if use_hex => {
                for unit in ch.encode_utf16(&mut [0; 2]) {
                    write!(escaped, "\\x{unit:x}").expect("writing to String");
                }
            }
            _ => escaped.push(ch),
        }
        after_hex = use_hex;
    }
    escaped
}

fn stylesheet_entries(value: &str) -> (Vec<&str>, &str) {
    let mut entries = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    let mut escaped = false;
    let mut end = value.len();
    for (index, ch) in value.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '"' => quoted = !quoted,
            ',' if !quoted => {
                entries.push(value[start..index].trim());
                start = index + 1;
            }
            ';' if !quoted => {
                end = index;
                break;
            }
            _ => (),
        }
    }
    entries.push(value[start..end].trim());
    entries.retain(|entry| !entry.is_empty() && *entry != "@Invalid()");
    (entries, &value[end..])
}
