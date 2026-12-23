use super::{Error, interface_css};
use crate::panel::config::Config;
use crate::panel::i18n::text as tr;
use gtk::{gdk, glib, prelude::*};
use std::{cell::OnceCell, fmt::Write, rc::Rc};

const ACTIVE: &str = "menu-colors";
const PRESET: &str = "menu-colors-preset: ";
const MENU: &str = "#labwc-panel popover.applications-menu";
const CONTEXT: &str = "#labwc-panel popover.applications-context";

struct Role {
    key: &'static str,
    label: &'static str,
    nodes: &'static [(&'static str, &'static str, &'static str)],
}

// Each entry connects one editor row to its CSS selectors and property.
const ROLES: &[Role] = &[
    Role {
        key: "window-background",
        label: "window-background",
        nodes: &[],
    },
    Role {
        key: "window-text",
        label: "window-text",
        nodes: &[],
    },
    Role {
        key: "view-background",
        label: "list-background",
        nodes: &[],
    },
    Role {
        key: "view-text",
        label: "list-text",
        nodes: &[],
    },
    Role {
        key: "button-background",
        label: "button-background",
        nodes: &[],
    },
    Role {
        key: "button-text",
        label: "button-text",
        nodes: &[],
    },
    Role {
        key: "background",
        label: "menu-background",
        nodes: &[(MENU, "> contents", "background-color")],
    },
    Role {
        key: "foreground",
        label: "menu-text-and-icons",
        nodes: &[
            (MENU, "> contents", "color"),
            (MENU, "list.navigation-sidebar row:not(:selected)", "color"),
            (MENU, "button.applications-action:not(:disabled)", "color"),
        ],
    },
    Role {
        key: "border",
        label: "outer-border",
        nodes: &[(MENU, "> contents", "border-color")],
    },
    Role {
        key: "left",
        label: "panel-menu-left-column",
        nodes: &[(MENU, ".applications-left", "background-color")],
    },
    Role {
        key: "right",
        label: "panel-menu-right-column",
        nodes: &[(MENU, ".applications-right", "background-color")],
    },
    Role {
        key: "divider",
        label: "panel-menu-separator",
        nodes: &[(MENU, ".applications-right > separator", "background-color")],
    },
    Role {
        key: "hover",
        label: "row-hover",
        nodes: &[(
            MENU,
            "list.navigation-sidebar row:hover:not(:disabled)",
            "background-color",
        )],
    },
    Role {
        key: "selected",
        label: "selected-row-background",
        nodes: &[(
            MENU,
            "list.navigation-sidebar row:selected",
            "background-color",
        )],
    },
    Role {
        key: "selected-text",
        label: "selected-row-text",
        nodes: &[(MENU, "list.navigation-sidebar row:selected", "color")],
    },
    Role {
        key: "button-hover",
        label: "button-hover",
        nodes: &[
            (MENU, "button.flat:hover:not(:disabled)", "background-color"),
            (
                CONTEXT,
                "button.flat:hover:not(:disabled)",
                "background-color",
            ),
        ],
    },
    Role {
        key: "button-pressed",
        label: "button-press",
        nodes: &[
            (
                MENU,
                "button.applications-action:active:not(:disabled)",
                "background-color",
            ),
            (
                CONTEXT,
                "button.flat:active:not(:disabled)",
                "background-color",
            ),
        ],
    },
    Role {
        key: "search-background",
        label: "search-background",
        nodes: &[
            (MENU, ".applications-search", "background-color"),
            (MENU, ".applications-search selection", "color"),
        ],
    },
    Role {
        key: "search-text",
        label: "search-text",
        nodes: &[
            (MENU, ".applications-search", "color"),
            (MENU, ".applications-search", "caret-color"),
            (MENU, ".applications-search placeholder", "color"),
            (MENU, ".applications-search selection", "background-color"),
        ],
    },
    Role {
        key: "search-focus",
        label: "search-focus-border",
        nodes: &[
            (MENU, ".applications-search:focus-within", "border-color"),
            (MENU, ".applications-search:focus-within", "outline-color"),
        ],
    },
    Role {
        key: "context-background",
        label: "context-menu-background",
        nodes: &[(CONTEXT, "> contents", "background-color")],
    },
    Role {
        key: "context-text",
        label: "context-menu-text",
        nodes: &[
            (CONTEXT, "> contents", "color"),
            (CONTEXT, "button.flat:not(:disabled)", "color"),
        ],
    },
];

struct Source {
    key: &'static str,
    label: &'static str,
    css: &'static str,
    modern_css: Option<&'static str>,
}

const SOURCES: &[Source] = &[
    Source {
        key: "",
        label: "default",
        css: "",
        modern_css: None,
    },
    Source {
        key: "custom",
        label: "custom-color",
        css: "",
        modern_css: None,
    },
    Source {
        key: "window",
        label: "gtk-theme-background",
        css: "@theme_bg_color",
        modern_css: None,
    },
    Source {
        key: "text",
        label: "gtk-theme-text",
        css: "@theme_fg_color",
        modern_css: None,
    },
    Source {
        key: "view",
        label: "gtk-list-background",
        css: "@theme_base_color",
        modern_css: None,
    },
    Source {
        key: "accent",
        label: "gtk-accent",
        css: "@theme_selected_bg_color",
        modern_css: Some("var(--accent-bg-color, @theme_selected_bg_color)"),
    },
    Source {
        key: "accent-text",
        label: "text-on-gtk-accent",
        css: "@theme_selected_fg_color",
        modern_css: Some("var(--accent-fg-color, @theme_selected_fg_color)"),
    },
    Source {
        key: "hover",
        label: "hover-shade",
        css: "mix(@theme_bg_color, @theme_fg_color, 0.13)",
        modern_css: None,
    },
    Source {
        key: "border",
        label: "border-shade",
        css: "mix(@theme_bg_color, @theme_fg_color, 0.30)",
        modern_css: None,
    },
    Source {
        key: "transparent",
        label: "transparent",
        css: "transparent",
        modern_css: None,
    },
];
const CUSTOM: u32 = 1;

#[derive(Clone, Default, PartialEq)]
enum Choice {
    #[default]
    Default,
    Inherit(usize),
    Custom(gdk::RGBA),
}

impl Choice {
    fn read(value: &str) -> Self {
        if let Some(color) = value.strip_prefix("custom:") {
            return gdk::RGBA::parse(color).map_or(Self::Default, Self::Custom);
        }
        match SOURCES.iter().position(|source| source.key == value) {
            Some(index) if index > CUSTOM as usize => Self::Inherit(index),
            _ => Self::Default,
        }
    }

    fn css(&self, modern: bool) -> Option<String> {
        match self {
            Self::Default => None,
            Self::Inherit(index) => {
                let source = &SOURCES[*index];
                Some(
                    if modern {
                        source.modern_css.unwrap_or(source.css)
                    } else {
                        source.css
                    }
                    .into(),
                )
            }
            Self::Custom(color) => Some(color.to_string()),
        }
    }
}

fn read(keys: &glib::KeyFile, group: &str) -> Vec<Choice> {
    ROLES
        .iter()
        .map(|role| {
            keys.string(group, role.key)
                .map_or(Choice::Default, |value| Choice::read(&value))
        })
        .collect()
}

fn write(keys: &glib::KeyFile, group: &str, colors: &[Choice]) {
    for (role, color) in ROLES.iter().zip(colors) {
        let value = match color {
            Choice::Default => {
                let _ = keys.remove_key(group, role.key);
                continue;
            }
            Choice::Inherit(index) => SOURCES[*index].key.into(),
            Choice::Custom(color) => format!("custom:{color}"),
        };
        keys.set_string(group, role.key, &value);
    }
}

fn rule(css: &mut String, selector: &str, property: &str, value: &str) {
    let image = if property == "background-color" {
        " background-image: none;"
    } else {
        ""
    };
    writeln!(css, "{selector} {{ {property}: {value};{image} }}").expect("writing to String");
}

fn stylesheet(colors: &[Choice], modern: bool) -> String {
    let mut css = String::new();
    for (role, choice) in ROLES.iter().zip(colors) {
        let Some(color) = choice.css(modern) else {
            continue;
        };
        for (scope, selector, property) in role.nodes {
            rule(&mut css, &format!("{scope} {selector}"), property, &color);
        }
    }
    css
}

pub(super) fn for_gtk(keys: &glib::KeyFile, gtk4: bool) -> String {
    global_stylesheet(
        &read(keys, ACTIVE),
        gtk4,
        gtk4 && gtk::minor_version() >= 16,
    )
}

fn global_stylesheet(colors: &[Choice], gtk4: bool, modern: bool) -> String {
    const BUTTONS: &str = "button:not(.flat):not(.model):not(.suggested-action):not(.destructive-action):not(.panel-button):not(:disabled)";
    const VIEWS: &str = ".view, treeview.view, iconview.view, textview text, list, listview, columnview, flowbox, list.navigation-sidebar";
    const SELECTED: &str =
        "row:selected, .view:selected, treeview.view:selected, flowboxchild:selected";
    let (menus, context, menu_hover, search, search_focus) = if gtk4 {
        (
            "popover > contents, menubar",
            "popover.menu > contents",
            "popover.menu button.model:hover",
            "entry.search:not(.error):not(.warning), searchentry:not(.error):not(.warning)",
            "entry.search:focus-within:not(.error):not(.warning), searchentry:focus-within:not(.error):not(.warning)",
        )
    } else {
        (
            "menu, menu.background, popover, menubar",
            "menu.context-menu, popover.context-menu",
            "menuitem:hover",
            "entry.search:not(.error):not(.warning)",
            "entry.search:focus:not(.error):not(.warning)",
        )
    };
    let mut css = String::new();
    let mut variables = String::new();
    for (role, choice) in ROLES.iter().zip(colors) {
        let Some(color) = choice.css(modern) else {
            continue;
        };
        let (selector, property, variable) = match role.key {
            "window-background" => ("window", "background-color", Some("--window-bg-color")),
            "window-text" => ("window", "color", Some("--window-fg-color")),
            "view-background" => (VIEWS, "background-color", Some("--view-bg-color")),
            "view-text" => (VIEWS, "color", Some("--view-fg-color")),
            "button-background" => (BUTTONS, "background-color", None),
            "button-text" => (BUTTONS, "color", None),
            "background" => (menus, "background-color", Some("--popover-bg-color")),
            "foreground" => (menus, "color", Some("--popover-fg-color")),
            "border" => (menus, "border-color", None),
            "hover" => (
                "row:hover:not(:disabled), flowboxchild:hover",
                "background-color",
                None,
            ),
            "selected" => (SELECTED, "background-color", None),
            "selected-text" => (SELECTED, "color", None),
            "button-hover" => {
                rule(&mut css, menu_hover, "background-color", &color);
                rule(
                    &mut css,
                    &format!("{BUTTONS}:hover"),
                    "background-color",
                    &color,
                );
                continue;
            }
            "button-pressed" => {
                rule(
                    &mut css,
                    &format!("{BUTTONS}:active"),
                    "background-color",
                    &color,
                );
                continue;
            }
            "search-background" => (search, "background-color", None),
            "search-text" => {
                rule(&mut css, search, "caret-color", &color);
                (search, "color", None)
            }
            "search-focus" => {
                rule(&mut css, search_focus, "outline-color", &color);
                (search_focus, "border-color", None)
            }
            "context-background" => (context, "background-color", None),
            "context-text" => (context, "color", None),
            _ => continue,
        };
        rule(&mut css, selector, property, &color);
        if modern && let Some(name) = variable {
            writeln!(variables, "    {name}: {color};").expect("writing to String");
        }
    }
    if !variables.is_empty() {
        writeln!(css, ":root {{\n{variables}}}").expect("writing to String");
    }
    css
}

pub(in crate::panel) fn refresh(config: &Config) {
    preview(&read(&config.keys, ACTIVE));
}

pub(in crate::panel) fn receive_preview(message: &str) {
    if message.len() > 48 * 1024 {
        return;
    }
    let data = glib::base64_decode(message);
    let keys = glib::KeyFile::new();
    if let Ok(text) = std::str::from_utf8(&data)
        && keys.load_from_data(text, glib::KeyFileFlags::NONE).is_ok()
    {
        preview(&read(&keys, ACTIVE));
    }
}

fn preview(colors: &[Choice]) {
    thread_local! {
        static CSS: OnceCell<gtk::CssProvider> = const { OnceCell::new() };
    }
    if let Some(display) = gdk::Display::default() {
        CSS.with(|cell| {
            let provider = cell.get_or_init(|| {
                let provider = gtk::CssProvider::new();
                gtk::style_context_add_provider_for_display(
                    &display,
                    &provider,
                    gtk::STYLE_PROVIDER_PRIORITY_USER + 5,
                );
                provider
            });
            provider.load_from_data(&stylesheet(colors, gtk::minor_version() >= 16));
        });
    }
}

struct ColorRow {
    source: gtk::DropDown,
    color: gtk::ColorDialogButton,
}

impl ColorRow {
    fn set(&self, value: &Choice) {
        let index = match value {
            Choice::Default => 0,
            Choice::Inherit(index) => *index as u32,
            Choice::Custom(color) => {
                self.color.set_rgba(color);
                CUSTOM
            }
        };
        self.source.set_selected(index);
    }

    fn choice(&self) -> Choice {
        match self.source.selected() {
            CUSTOM => Choice::Custom(self.color.rgba()),
            index if (index as usize) < SOURCES.len() && index > CUSTOM => {
                Choice::Inherit(index as usize)
            }
            _ => Choice::Default,
        }
    }
}

fn apply_status(label: &gtk::Label, result: Result<&str, Error>) {
    match result {
        Ok(message) => {
            label.remove_css_class("error");
            label.set_text(message);
        }
        Err(error) => {
            label.add_css_class("error");
            label.set_text(&error.to_string());
        }
    }
}

pub(super) struct Editor {
    rows: Rc<Vec<ColorRow>>,
    accent_source: gtk::DropDown,
    accent_color: gtk::ColorDialogButton,
}

impl Editor {
    pub(super) fn new(config: Rc<Config>) -> (gtk::Box, Self) {
        let page = gtk::Box::new(gtk::Orientation::Vertical, 10);
        let hint = gtk::Label::builder()
            .label(tr(
                "changes-appear-immediately-in-the-panel-menu-apply-colors",
            ))
            .xalign(0.0)
            .wrap(true)
            .build();
        hint.add_css_class("dim-label");
        page.append(&hint);
        let presets = gtk::StringList::new(&[tr("applied-colors")]);
        let mut names = config
            .keys
            .groups()
            .into_iter()
            .filter_map(|group| group.strip_prefix(PRESET).map(str::to_owned))
            .collect::<Vec<_>>();
        names.sort_unstable();
        for name in names {
            presets.append(&name);
        }

        let preset = gtk::DropDown::new(Some(presets.clone()), gtk::Expression::NONE);
        preset.set_hexpand(true);
        preset.update_property(&[gtk::accessible::Property::Label(tr(
            "interface-color-preset",
        ))]);
        page.append(&preset);

        let saved_accent = super::panel_accent(&config);
        let accent_source = gtk::DropDown::from_strings(&[tr("gtk-accent"), tr("custom-color")]);
        accent_source.set_selected(if saved_accent.is_some() { 1 } else { 0 });
        accent_source.update_property(&[gtk::accessible::Property::Label(tr("panel-accent-color"))]);
        let accent_dialog = gtk::ColorDialog::builder()
            .title(tr("panel-accent-color"))
            .with_alpha(false)
            .build();
        let accent_color = gtk::ColorDialogButton::new(Some(accent_dialog));
        accent_color.update_property(&[gtk::accessible::Property::Label(tr("panel-accent-color"))]);
        accent_color.set_rgba(&saved_accent.unwrap_or_else(|| {
            gdk::RGBA::parse("#3584e4").expect("valid Adwaita blue")
        }));
        accent_color.set_sensitive(accent_source.selected() == 1);
        let picker = accent_color.clone();
        accent_source
            .connect_selected_notify(move |source| picker.set_sensitive(source.selected() == 1));
        let accent_controls = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let accent_label = gtk::Label::new(Some(tr("panel-accent-color")));
        accent_label.set_xalign(0.0);
        accent_label.set_hexpand(true);
        accent_label.set_wrap(true);
        accent_controls.append(&accent_label);
        accent_controls.append(&accent_source);
        accent_controls.append(&accent_color);
        page.append(&accent_controls);

        let save_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let name = gtk::Entry::builder()
            .placeholder_text(tr("preset-name"))
            .hexpand(true)
            .max_length(64)
            .build();
        let save = gtk::Button::with_label(tr("save-preset"));
        save_row.append(&name);
        save_row.append(&save);
        page.append(&save_row);

        let status = gtk::Label::builder().xalign(0.0).wrap(true).build();
        page.append(&status);

        let grid = gtk::Grid::builder()
            .row_spacing(8)
            .column_spacing(10)
            .build();
        page.append(&grid);
        let rows: Rc<Vec<ColorRow>> = Rc::new(
            ROLES
                .iter()
                .zip(read(&config.keys, ACTIVE))
                .enumerate()
                .map(|(index, (role, value))| {
                    let label = gtk::Label::builder()
                        .label(tr(role.label))
                        .xalign(0.0)
                        .hexpand(true)
                        .wrap(true)
                        .build();
                    let source = gtk::DropDown::from_strings(
                        &SOURCES
                            .iter()
                            .map(|source| tr(source.label))
                            .collect::<Vec<_>>(),
                    );
                    source.update_property(&[gtk::accessible::Property::Label(tr(role.label))]);
                    let dialog = gtk::ColorDialog::builder()
                        .title(tr(role.label))
                        .with_alpha(true)
                        .build();
                    let color = gtk::ColorDialogButton::new(Some(dialog));
                    color.set_rgba(&gdk::RGBA::new(0.5, 0.5, 0.5, 1.0));
                    let sample = gtk::Box::builder().width_request(38).height_request(22)
                        .valign(gtk::Align::Center).build();
                    sample.add_css_class("interface-color-sample");
                    let sample_style = gtk::CssProvider::new();
                    #[allow(deprecated)]
                    sample.style_context().add_provider(&sample_style, gtk::STYLE_PROVIDER_PRIORITY_USER + 6);
                    let chip = gtk::Stack::new();
                    chip.add_named(&sample, Some("sample"));
                    chip.add_named(&color, Some("custom"));
                    let chip_ref = chip.downgrade();
                    let show_source = move |source: &gtk::DropDown| {
                        let Some(chip) = chip_ref.upgrade() else { return };
                        let index = source.selected();
                        chip.set_visible_child_name(if index == CUSTOM { "custom" } else { "sample" });
                        let value = Choice::Inherit(index as usize);
                        let fill = if index > CUSTOM && (index as usize) < SOURCES.len() {
                            value.css(gtk::minor_version() >= 16).unwrap_or_default()
                        } else {
                            "transparent".into()
                        };
                        sample_style.load_from_data(&format!(
                            ".interface-color-sample {{ background-color: {fill}; border: 1px solid alpha(currentColor, 0.30); border-radius: 4px; }}"
                        ));
                    };
                    show_source(&source);
                    source.connect_selected_notify(show_source);
                    grid.attach(&label, 0, index as i32, 1, 1);
                    grid.attach(&source, 1, index as i32, 1, 1);
                    grid.attach(&chip, 2, index as i32, 1, 1);
                    let row = ColorRow { source, color };
                    row.set(&value);
                    row
                })
                .collect(),
        );

        preset.connect_selected_notify({
            let rows = rows.clone();
            let config = config.clone();
            let presets = presets.clone();
            let name = name.clone();
            move |preset| {
                let selected = preset.selected();
                let group = if selected == 0 {
                    name.set_text("");
                    ACTIVE.to_owned()
                } else if let Some(selected_name) = presets.string(selected) {
                    name.set_text(&selected_name);
                    format!("{PRESET}{selected_name}")
                } else {
                    return;
                };
                for (row, color) in rows.iter().zip(read(&config.keys, &group)) {
                    row.set(&color);
                }
            }
        });
        let draft = Rc::downgrade(&rows);
        let remote = config.options.settings_window;
        let update = move || {
            if let Some(rows) = draft.upgrade() {
                let colors = rows.iter().map(ColorRow::choice).collect::<Vec<_>>();
                if remote {
                    let keys = glib::KeyFile::new();
                    write(&keys, ACTIVE, &colors);
                    let data = keys.to_data();
                    let _ = std::io::Write::write_fmt(
                        &mut std::io::stdout(),
                        format_args!("preview {}\n", glib::base64_encode(data.as_bytes())),
                    );
                } else {
                    preview(&colors);
                }
            }
        };
        for row in rows.iter() {
            let page_ref = page.downgrade();
            let update_choice = update.clone();
            row.source.connect_selected_notify(move |_| {
                if page_ref.upgrade().is_some_and(|page| page.is_mapped()) {
                    update_choice();
                }
            });
            let page_ref = page.downgrade();
            let update_color = update.clone();
            row.color.connect_rgba_notify(move |_| {
                if page_ref.upgrade().is_some_and(|page| page.is_mapped()) {
                    update_color();
                }
            });
        }
        page.connect_map(move |_| update());
        let saved = config.clone();
        page.connect_unmap(move |_| {
            if remote {
                let _ = std::io::Write::write_all(&mut std::io::stdout(), b"preview-reset\n");
            } else {
                refresh(&saved);
            }
        });

        let editor = Self {
            rows,
            accent_source,
            accent_color,
        };
        save.connect_clicked({
            let rows = editor.rows.clone();
            let preset = preset.downgrade();
            move |_| {
                let name_text = name.text();
                let name = name_text.trim();
                if name.is_empty()
                    || name.contains(['[', ']'])
                    || name.chars().any(char::is_control)
                {
                    apply_status(
                        &status,
                        Err(tr("enter-a-preset-name-without-square-brackets").into()),
                    );
                    return;
                }
                let colors = rows.iter().map(ColorRow::choice).collect::<Vec<_>>();
                let result = config.update(|candidate| {
                    let group = format!("{PRESET}{name}");
                    candidate.keys.set_boolean(&group, "preset", true);
                    write(&candidate.keys, &group, &colors);
                });
                if result.is_ok()
                    && let Some(preset) = preset.upgrade()
                {
                    let index = (1..presets.n_items())
                        .find(|&i| presets.string(i).as_deref() == Some(name))
                        .unwrap_or_else(|| {
                            let index = presets.n_items();
                            presets.append(name);
                            index
                        });
                    preset.set_selected(index);
                }
                apply_status(&status, result.map(|()| tr("preset-saved")));
            }
        });
        (page, editor)
    }

    pub(super) fn apply(&self, config: &Config) -> Result<String, Error> {
        let colors = self.rows.iter().map(ColorRow::choice).collect::<Vec<_>>();
        let accent = (self.accent_source.selected() == 1)
            .then(|| self.accent_color.rgba().to_string());
        let save = || {
            config.update(|candidate| {
                write(&candidate.keys, ACTIVE, &colors);
                if let Some(accent) = &accent {
                    candidate.keys.set_string("panel", "accent-color", accent);
                } else {
                    let _ = candidate.keys.remove_key("panel", "accent-color");
                }
            })
        };

        let interface_changed = colors != read(&config.keys, ACTIVE);
        if interface_changed {
            let modern = gtk::minor_version() >= 16;
            let changes =
                interface_css::changes(|gtk4| global_stylesheet(&colors, gtk4, gtk4 && modern))?;
            super::transaction::install(&changes, None, &config.options.path, save)?;
            super::reload_interface();
        } else {
            save()?;
        }
        refresh(config);
        super::refresh_panel_accent(config);
        let status = if interface_changed {
            "colors-applied-open-gtk-applications-may-need-to-restart"
        } else {
            "settings-applied-and-saved"
        };
        Ok(tr(status).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_round_trip_without_overriding_inherited_defaults() {
        let mut colors = vec![Choice::Default; ROLES.len()];
        colors[0] = Choice::Custom(gdk::RGBA::new(1.0, 0.0, 0.0, 0.5));
        colors[6] = Choice::Inherit(5);
        let keys = glib::KeyFile::new();
        write(&keys, "Test", &colors);
        let loaded = read(&keys, "Test");
        assert_eq!(stylesheet(&loaded, true), stylesheet(&colors, true));
        assert!(stylesheet(&loaded, true).contains("var(--accent-bg-color"));
        assert!(
            global_stylesheet(&loaded, false, false)
                .contains("background-color: @theme_selected_bg_color")
        );
        assert!(global_stylesheet(&loaded, true, true).contains("--window-bg-color: rgba("));
        assert!(!global_stylesheet(&loaded, false, false).contains(":root"));
        assert!(!stylesheet(&loaded, false).contains("border-color"));
        assert!(matches!(
            Choice::read("custom:red; broken"),
            Choice::Default
        ));
        write(&keys, "Test", &vec![Choice::Default; ROLES.len()]);
        assert!(stylesheet(&read(&keys, "Test"), true).is_empty());
    }
}
