use super::Palette;

pub(super) fn stylesheet(palette: &Palette, gtk4: bool, gtk_minor: u32) -> String {
    let mut css = include_str!("../../../styles/theme-colors.css")
        .replace("$accent-foreground", accent_foreground(palette.accent))
        .replace("$foreground", palette.foreground)
        .replace("$background", palette.background)
        .replace("$accent", palette.accent);
    css.push_str(include_str!("../../../styles/palette.css"));
    css.push_str(include_str!("../../../styles/accent.css"));
    css.push_str(if gtk4 {
        include_str!("../../../styles/gtk4.css")
    } else {
        include_str!("../../../styles/gtk3.css")
    });
    if gtk4 && gtk_minor >= 16 {
        add_adwaita_colors(&mut css, gtk_minor);
    }
    css
}

fn add_adwaita_colors(css: &mut String, gtk_minor: u32) {
    if gtk_minor >= 20 {
        css.push_str("\n@media (prefers-contrast: no-preference) {\n");
    }
    css.push_str(include_str!("../../../styles/libadwaita.css"));
    if gtk_minor >= 20 {
        css.push_str("}\n");
    }
}

pub(super) fn accent_foreground(accent: &str) -> &'static str {
    let channel = |start| {
        let encoded = f64::from(
            u8::from_str_radix(&accent[start..start + 2], 16)
                .expect("catalog color must be #rrggbb"),
        ) / 255.0;
        if encoded <= 0.04045 {
            encoded / 12.92
        } else {
            ((encoded + 0.055) / 1.055).powf(2.4)
        }
    };
    let luminance = 0.2126 * channel(1) + 0.7152 * channel(3) + 0.0722 * channel(5);
    if luminance > 0.179 {
        "#000000"
    } else {
        "#ffffff"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gtk3_gets_named_colors_and_gtk4_gets_adwaita_variables() {
        let palette = Palette {
            background: "#ffffff",
            foreground: "#000000",
            accent: "#00aaaa",
        };
        for css in [stylesheet(&palette, false, 20), stylesheet(&palette, true, 14)] {
            assert!(!css.contains(":root"));
            assert!(css.contains("@define-color theme_selected_bg_color @studio_selected_bg;"));
            assert!(css.contains("@define-color accent_fg_color @theme_selected_fg_color;"));
            assert!(css.contains("button.suggested-action:not(.flat):not(:disabled)"));
        }
        let css = stylesheet(&palette, true, 18);
        assert!(css.contains("--sidebar-bg-color: @sidebar_bg_color;"));
        assert!(css.contains("--popover-bg-color: @popover_bg_color;"));
        assert!(css.contains("@define-color studio_selected_fg #000000;"));
        assert!(css.contains("--accent-bg-color: @theme_selected_bg_color;"));
        assert!(css.contains("--accent-fg-color: @theme_selected_fg_color;"));
        assert!(!css.contains("--accent-color:"));
        assert!(
            stylesheet(&palette, true, 20).contains("@media (prefers-contrast: no-preference)")
        );
        assert_eq!(accent_foreground("#2d2d2d"), "#ffffff");
    }
}
