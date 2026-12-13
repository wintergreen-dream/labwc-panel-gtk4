use gtk::{gdk_pixbuf::Pixbuf, gio, prelude::*};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
};

type Color = [u8; 3];

struct Palette {
    theme: gtk::IconTheme,
    colors: HashMap<String, Option<Color>>,
}

impl Palette {
    fn new(theme: gtk::IconTheme) -> Self {
        Self {
            theme,
            colors: HashMap::new(),
        }
    }

    fn clear(&mut self) {
        self.colors.clear();
    }

    fn apply(&mut self, icon: Option<&gio::Icon>, style: &gtk::CssProvider) {
        let color = icon.and_then(|icon| {
            let key = icon.to_string()?.to_string();
            if let Some(color) = self.colors.get(&key) {
                return *color;
            }
            let color = self.read(icon);
            if self.colors.len() >= 128 {
                self.colors.clear();
            }
            self.colors.insert(key, color);
            color
        });
        let Some([r, g, b]) = color else {
            style.load_from_data("");
            return;
        };
        style.load_from_data(&format!(
            r#"
            #labwc-panel button.task:hover:not(:disabled),
            #labwc-panel button.task.active:not(:disabled),
            #labwc-panel button.task.drag-file-hover:not(:disabled) {{
                background-image: none;
                color: @theme_fg_color;
            }}
            #labwc-panel button.task:hover:not(:disabled),
            #labwc-panel button.task.drag-file-hover:not(:disabled) {{
                background-color: rgba({r}, {g}, {b}, 0.38);
            }}
            #labwc-panel button.task.active:not(:disabled) {{
                background-color: rgba({r}, {g}, {b}, 0.50);
            }}
            #labwc-panel button.task.active:hover:not(:disabled) {{
                background-color: rgba({r}, {g}, {b}, 0.58);
            }}
            "#
        ));
    }

    fn read(&self, icon: &gio::Icon) -> Option<Color> {
        let paintable = self.theme.lookup_by_gicon(
            icon,
            32,
            1,
            gtk::TextDirection::None,
            gtk::IconLookupFlags::empty(),
        );
        if paintable.is_symbolic() {
            return None;
        }
        let file = paintable.file()?;
        if !file.is_native() && file.uri_scheme().as_deref() != Some("resource") {
            return None;
        }
        let stream = file.read(gio::Cancellable::NONE).ok()?;
        let pixbuf =
            Pixbuf::from_stream_at_scale(&stream, 32, 32, true, gio::Cancellable::NONE).ok()?;
        let bytes = pixbuf.read_pixel_bytes();
        let pixels = bytes.chunks(pixbuf.rowstride() as usize).flat_map(|row| {
            row.chunks_exact(pixbuf.n_channels() as usize)
                .take(pixbuf.width() as usize)
        });
        dominant(pixels)
    }
}

thread_local! {
    static THEME_CHANGED: Cell<bool> = const { Cell::new(false) };
    static PALETTE: RefCell<Option<Palette>> = const { RefCell::new(None) };
}

pub fn apply(widget: &impl IsA<gtk::Widget>, icon: Option<&gio::Icon>, style: &gtk::CssProvider) {
    PALETTE.with_borrow_mut(|palette| {
        let palette = palette.get_or_insert_with(|| {
            let theme = gtk::IconTheme::for_display(&widget.display());
            theme.connect_changed(|_| THEME_CHANGED.set(true));
            Palette::new(theme)
        });
        if THEME_CHANGED.replace(false) {
            palette.clear();
        }
        palette.apply(icon, style);
    });
}

#[allow(deprecated)]
pub fn style_for(button: &impl IsA<gtk::Widget>) -> gtk::CssProvider {
    let style = gtk::CssProvider::new();
    button
        .style_context()
        .add_provider(&style, super::theme::PANEL_ROLE_PRIORITY + 1);
    style
}

fn dominant<'a>(pixels: impl Iterator<Item = &'a [u8]>) -> Option<Color> {
    // Group similar hues before selecting, so gradients and antialiasing don't split the vote.
    let mut hues = [[0.0_f64; 4]; 12];
    for pixel in pixels {
        let r = f64::from(pixel[0]);
        let g = f64::from(pixel[1]);
        let b = f64::from(pixel[2]);
        let alpha = f64::from(pixel.get(3).copied().unwrap_or(255)) / 255.0;
        let high = r.max(g).max(b);
        let span = high - r.min(g).min(b);
        if alpha < 0.5 || span < 24.0 || high < 48.0 {
            continue;
        }
        let hue = if high == r {
            ((g - b) / span).rem_euclid(6.0)
        } else if high == g {
            (b - r) / span + 2.0
        } else {
            (r - g) / span + 4.0
        };
        let bucket = (hue * 2.0).round() as usize % hues.len();
        let weight = alpha * span / high;
        for (sum, channel) in hues[bucket][..3].iter_mut().zip([r, g, b]) {
            *sum += channel * weight;
        }
        hues[bucket][3] += weight;
    }
    let [r, g, b, weight] = hues.into_iter().max_by(|a, b| a[3].total_cmp(&b[3]))?;
    if weight < 2.0 {
        return None;
    }
    let scale = (r.max(g).max(b) / weight).max(1.0);
    let brightness = scale.max(206.0);
    Some([r, g, b].map(|sum| (sum * brightness / (weight * scale)).round() as u8))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_chromatic_pixels_and_ignores_gray_or_transparent_background() {
        let gray = [220, 220, 220, 255];
        let transparent = [240, 10, 20, 0];
        assert_eq!(
            dominant(
                [gray, transparent]
                    .iter()
                    .cycle()
                    .take(20)
                    .map(|pixel| pixel.as_slice())
            ),
            None
        );
        let blue = [10, 45, 120, 255];
        let colors = [gray, transparent, blue];
        let pixels = colors.iter().cycle().take(30).map(|pixel| pixel.as_slice());
        assert_eq!(dominant(pixels), Some([17, 77, 206]));
    }
}
