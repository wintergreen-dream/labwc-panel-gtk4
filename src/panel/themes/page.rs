use super::{Profile, TARGETS, catalog::THEMES, font, menu_colors::Editor};
use crate::panel::config::Config;
use crate::panel::i18n::{message as tr_format, text as tr};
use gtk::prelude::*;
use std::rc::Rc;

pub struct Pages {
    pub tabs: gtk::Stack,
    theme: gtk::DropDown,
    dark: gtk::CheckButton,
    checks: [gtk::CheckButton; 5],
    editor: Editor,
    theme_status: gtk::Label,
    editor_status: gtk::Label,
    font: gtk::FontDialogButton,
    font_status: gtk::Label,
}

impl Pages {
    pub fn apply(&self, config: &Config, applied: impl FnOnce()) {
        let tab = self.tabs.visible_child_name();
        let (status, result) = match tab.as_deref() {
            Some("menu-colors") => (
                &self.editor_status,
                self.editor.apply(config).inspect(|_| applied()),
            ),
            Some("font") => (
                &self.font_status,
                font::apply(config, &self.font).inspect(|_| applied()),
            ),
            _ => {
                let profile = Profile {
                    index: self.theme.selected() as usize,
                    dark: self.dark.is_active(),
                    targets: self.checks.each_ref().map(|check| check.is_active()),
                };
                (&self.theme_status, profile.apply(config).inspect(|_| applied()))
            }
        };
        match result {
            Ok(result) => {
                status.remove_css_class("error");
                status.set_text(&result);
            }
            Err(error) => {
                status.add_css_class("error");
                status.set_text(&tr_format(
                    "could-not-apply-settings",
                    &[("error", format!("{}", error))],
                ));
            }
        }
    }
}

pub fn add_page(stack: &gtk::Stack, config: Rc<Config>) -> Pages {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 12);
    page.set_margin_end(8);
    let theme =
        gtk::DropDown::from_strings(&THEMES.iter().map(|theme| theme.title()).collect::<Vec<_>>());
    theme.update_property(&[gtk::accessible::Property::Label(tr("theme"))]);
    let initial = Profile::from_config(&config).unwrap_or(Profile {
        index: 0,
        dark: super::theme::saved_mode(&config).unwrap_or(true),
        targets: [true; 5],
    });
    theme.set_selected(initial.index as u32);
    page.append(&theme);

    let variants = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    let dark = gtk::CheckButton::with_label(tr("dark"));
    let light = gtk::CheckButton::with_label(tr("light"));
    light.set_group(Some(&dark));
    if initial.dark {
        dark.set_active(true);
    } else {
        light.set_active(true);
    }
    variants.append(&dark);
    variants.append(&light);
    page.append(&variants);

    let preview = gtk::Label::new(Some(tr("sample-text")));
    preview.set_xalign(0.0);
    preview.add_css_class("panel-theme-preview");
    let preview_css = gtk::CssProvider::new();
    #[allow(deprecated)]
    preview
        .style_context()
        .add_provider(&preview_css, gtk::STYLE_PROVIDER_PRIORITY_USER + 2);
    let refresh = {
        let selected = theme.downgrade();
        let dark = dark.downgrade();
        move || {
            if let (Some(selected), Some(dark)) = (selected.upgrade(), dark.upgrade())
                && let Some(theme) = THEMES.get(selected.selected() as usize)
            {
                let colors = &theme.variant(dark.is_active()).colors;
                preview_css.load_from_data(&include_str!("../../../styles/theme-preview.css")
                    .replace("$background", colors.background)
                    .replace("$foreground", colors.foreground)
                    .replace("$accent", colors.accent));
            }
        }
    };
    refresh();
    let refresh_theme = refresh.clone();
    theme.connect_selected_notify(move |_| refresh_theme());
    dark.connect_toggled(move |_| refresh());
    page.append(&preview);

    let group = gtk::Label::new(Some(tr("apply-to")));
    group.set_xalign(0.0);
    group.add_css_class("heading");
    page.append(&group);
    let targets = gtk::Grid::builder()
        .column_spacing(18)
        .row_spacing(6)
        .build();
    let checks: [gtk::CheckButton; 5] = std::array::from_fn(|i| {
        let button = gtk::CheckButton::with_label(TARGETS[i]);
        button.set_active(initial.targets[i]);
        targets.attach(&button, (i % 3) as i32, (i / 3) as i32, 1, 1);
        button
    });
    page.append(&targets);

    let theme_status = status_label();
    page.append(&theme_status);

    let tabs = gtk::Stack::new();
    tabs.set_vhomogeneous(false);
    tabs.set_vexpand(true);
    let switcher = gtk::StackSwitcher::builder()
        .stack(&tabs)
        .halign(gtk::Align::Start)
        .build();
    let root = gtk::Box::new(gtk::Orientation::Vertical, 10);
    root.append(&switcher);
    root.append(&tabs);
    tabs.add_titled(&scroll(&page), Some("theme"), tr("theme"));

    let (editor_page, editor) = Editor::new(config);
    let editor_status = status_label();
    editor_page.prepend(&editor_status);
    tabs.add_titled(
        &scroll(&editor_page),
        Some("menu-colors"),
        tr("interface-colors"),
    );

    let font_page = gtk::Box::new(gtk::Orientation::Vertical, 12);
    let font = font::picker();
    font.update_property(&[gtk::accessible::Property::Label(tr("global-font"))]);
    font_page.append(&font);
    let hint = gtk::Label::new(Some(tr("global-font-description")));
    hint.set_xalign(0.0);
    hint.set_wrap(true);
    font_page.append(&hint);
    let font_status = status_label();
    font_page.append(&font_status);
    tabs.add_titled(&scroll(&font_page), Some("font"), tr("global-font"));

    stack.add_titled(&root, Some("themes"), tr("themes"));
    Pages {
        tabs,
        theme,
        dark,
        checks,
        editor,
        theme_status,
        editor_status,
        font,
        font_status,
    }
}

fn status_label() -> gtk::Label {
    let status = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .selectable(true)
        .build();
    status.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    status.set_max_width_chars(48);
    status
}

fn scroll(page: &gtk::Box) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(page)
        .build()
}
