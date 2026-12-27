use super::{Error, path_error, read_text};
use crate::panel::i18n::text as tr;
use gtk::glib;
use std::path::PathBuf;

const BEGIN: &str = "/* BEGIN labwc-panel interface colors */";
const END: &str = "/* END labwc-panel interface colors */";
pub(super) const GTK_DIRS: [&str; 2] = ["gtk-3.0", "gtk-4.0"];

pub(super) fn gtk_css_path(toolkit: &str) -> PathBuf {
    glib::user_config_dir().join(toolkit).join("gtk.css")
}

pub(super) fn with_colors(mut css: String, colors: &str) -> Result<String, Error> {
    if let Some(start) = css.find(BEGIN) {
        let end = css[start..]
            .find(END)
            .ok_or(tr("the-interface-color-block-in-gtk-css-is-not"))?
            + start
            + END.len();
        let end = end + usize::from(css.as_bytes().get(end) == Some(&b'\n'));
        css.replace_range(start..end, "");
    }
    if !colors.is_empty() {
        if !css.is_empty() && !css.ends_with('\n') {
            css.push('\n');
        }
        css.push_str(BEGIN);
        css.push('\n');
        css.push_str(colors);
        css.push_str(END);
        css.push('\n');
    }
    Ok(css)
}

pub(super) fn changes(colors: impl Fn(bool) -> String) -> Result<Vec<super::FileChange>, Error> {
    GTK_DIRS
        .into_iter()
        .zip([false, true])
        .filter_map(|(toolkit, is_gtk4)| {
            let path = gtk_css_path(toolkit);
            let current = match read_text(&path) {
                Ok(text) => text,
                Err(error) => return Some(Err(path_error(tr("could-not-read-2"), &path, error))),
            };
            match with_colors(current.clone(), &colors(is_gtk4)) {
                Ok(updated) if updated == current => None,
                Ok(updated) => Some(Ok((path, updated))),
                Err(error) => Some(Err(path_error(tr("could-not-update"), &path, error))),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacement_and_reset_only_change_the_managed_block() {
        let css = "/* User's rules */\n".to_owned();
        let first = with_colors(css.clone(), "window { color: red; }\n").unwrap();
        let replacement = with_colors(first, "window { color: blue; }\n").unwrap();
        assert!(replacement.contains("color: blue"));
        assert!(!replacement.contains("color: red"));
        assert_eq!(replacement.matches(BEGIN).count(), 1);
        assert_eq!(with_colors(replacement, "").unwrap(), css);
    }
}
