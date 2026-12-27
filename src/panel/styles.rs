use gtk::gdk;

use super::{theme, themes};

pub(super) fn install(display: &gdk::Display) {
    let layout = gtk::CssProvider::new();
    layout.load_from_data(include_str!("../../styles/panel.css"));
    // GTK loads gtk.css at user priority, above these application defaults.
    gtk::style_context_add_provider_for_display(
        display,
        &layout,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    themes::remember_startup_css(&layout);

    let modern = gtk::minor_version() >= 16;
    for (rules, priority) in [
        (include_str!("../../styles/popup.css"), theme::PANEL_ROLE_PRIORITY),
        // Hover states take precedence over the theme palette preview.
        (include_str!("../../styles/interaction.css"), theme::PANEL_ROLE_PRIORITY + 2),
    ] {
        let provider = gtk::CssProvider::new();
        if modern {
            provider.load_from_data(&rules
                .replace("@theme_selected_bg_color", "var(--accent-bg-color, @theme_selected_bg_color)")
                .replace("@theme_selected_fg_color", "var(--accent-fg-color, @theme_selected_fg_color)"));
        } else {
            provider.load_from_data(rules);
        }
        gtk::style_context_add_provider_for_display(display, &provider, priority);
    }
}
