use super::{Config, tr, tr_format};
use gtk::{gdk, gio, glib, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::{cell::RefCell, path::PathBuf, rc::Rc};

const FITS: &[&str] = &["fill", "fit", "stretch"];

#[derive(Clone, PartialEq)]
pub(super) struct Wallpaper {
    pub enabled: bool,
    image: PathBuf,
    color: gdk::RGBA,
    fit: usize,
}

impl Wallpaper {
    pub fn read(config: &Config, connector: Option<&str>) -> Self {
        let group = connector.map(|name| format!("wallpaper:{name}"));
        let group = group
            .as_deref()
            .filter(|group| config.keys.has_group(group))
            .unwrap_or("desktop");
        let fit = config.get(group, "wallpaper-fit", FITS[0]);
        Self {
            enabled: config.keys.boolean("desktop", "wallpaper").unwrap_or(false),
            image: config
                .keys
                .string(group, "wallpaper-image")
                .unwrap_or_default()
                .as_str()
                .into(),
            color: gdk::RGBA::parse(config.get(group, "wallpaper-color", "#282c34"))
                .unwrap_or(gdk::RGBA::BLACK),
            fit: FITS.iter().position(|item| *item == fit).unwrap_or(0),
        }
    }

    pub fn save(&self, config: &Config, group: &str) {
        config
            .keys
            .set_string(group, "wallpaper-image", &self.image.to_string_lossy());
        config
            .keys
            .set_string(group, "wallpaper-color", &self.color.to_string());
        config
            .keys
            .set_string(group, "wallpaper-fit", FITS[self.fit]);
    }
}

pub(super) struct Surface {
    pub monitor: gdk::Monitor,
    window: gtk::Window,
    options: Wallpaper,
    size: (i32, i32, i32),
}

impl Surface {
    fn size(monitor: &gdk::Monitor) -> (i32, i32, i32) {
        let geometry = monitor.geometry();
        (geometry.width(), geometry.height(), monitor.scale_factor())
    }

    pub fn new(monitor: &gdk::Monitor, options: Wallpaper, closed: impl Fn() + 'static) -> Self {
        let window = wallpaper_window(monitor, &options);
        window.connect_close_request(move |window| {
            window.set_visible(false);
            closed();
            glib::Propagation::Stop
        });
        window.present();
        Self {
            monitor: monitor.clone(),
            window,
            options,
            size: Self::size(monitor),
        }
    }

    pub fn visible(&self) -> bool {
        self.window.is_visible()
    }

    pub fn update(&mut self, options: Wallpaper) {
        let size = Self::size(&self.monitor);
        if self.options != options || self.size != size {
            set_wallpaper(&self.window, &self.monitor, &options);
            self.options = options;
            self.size = size;
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        self.window.destroy();
    }
}
fn wallpaper_window(monitor: &gdk::Monitor, options: &Wallpaper) -> gtk::Window {
    let window = gtk::Window::builder().decorated(false).build();
    window.init_layer_shell();
    window.set_namespace(Some("labwc-panel-wallpaper"));
    window.set_layer(Layer::Background);
    window.set_monitor(Some(monitor));
    window.set_exclusive_zone(-1);
    window.set_keyboard_mode(KeyboardMode::None);
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        window.set_anchor(edge, true);
    }
    window.connect_realize(|window| {
        if let Some(surface) = window.surface() {
            surface.set_input_region(&gtk::cairo::Region::create());
        }
    });
    set_wallpaper(&window, monitor, options);
    window
}

fn set_wallpaper(window: &gtk::Window, monitor: &gdk::Monitor, options: &Wallpaper) {
    let overlay = gtk::Overlay::new();
    let background = gtk::DrawingArea::new();
    let color = options.color;
    background.set_draw_func(move |_, cr, _, _| {
        cr.set_source_rgb(
            color.red().into(),
            color.green().into(),
            color.blue().into(),
        );
        let _ = cr.paint();
    });
    overlay.set_child(Some(&background));
    if !options.image.as_os_str().is_empty() {
        let geometry = monitor.geometry();
        let scale = monitor.scale_factor().clamp(1, 4);
        let width = geometry.width().saturating_mul(scale).clamp(1, 8192);
        let height = geometry.height().saturating_mul(scale).clamp(1, 8192);
        match decode_wallpaper(&options.image, width, height, options.fit) {
            Ok(pixbuf) => {
                let image = gtk::Picture::for_paintable(&gdk::Texture::for_pixbuf(&pixbuf));
                image.set_can_shrink(true);
                image.set_content_fit(
                    [
                        gtk::ContentFit::Cover,
                        gtk::ContentFit::Contain,
                        gtk::ContentFit::Fill,
                    ][options.fit],
                );
                overlay.add_overlay(&image);
            }
            Err(error) => eprintln!(
                "{}",
                tr_format(
                    "wallpaper",
                    &[
                        ("a1", format!("{}", options.image.display())),
                        ("error", format!("{}", error))
                    ]
                )
            ),
        }
    }
    window.set_child(Some(&overlay));
}

fn decode_wallpaper(
    path: &std::path::Path,
    width: i32,
    height: i32,
    fit: usize,
) -> Result<gtk::gdk_pixbuf::Pixbuf, glib::Error> {
    // Scale during decode. The monitor texture does not retain the full-size photo.
    let (width, height) = if fit == 0
        && let Some((_, source_w, source_h)) = gtk::gdk_pixbuf::Pixbuf::file_info(path)
        && source_w > 0
        && source_h > 0
    {
        let factor = (f64::from(width) / f64::from(source_w))
            .max(f64::from(height) / f64::from(source_h))
            .min(1.0);
        (
            (f64::from(source_w) * factor).round().clamp(1.0, 8192.0) as i32,
            (f64::from(source_h) * factor).round().clamp(1.0, 8192.0) as i32,
        )
    } else {
        (width, height)
    };
    gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(path, width, height, fit != 2)
}

pub(super) fn settings(
    body: &gtk::Box,
    config: Rc<Config>,
    window: &gtk::Window,
    apply: impl Fn() + Clone + 'static,
) {
    let wall = Wallpaper::read(&config, None);
    let managed = gtk::CheckButton::with_label(tr("manage-desktop-background"));
    managed.set_active(wall.enabled);
    body.append(&managed);
    let separate = gtk::CheckButton::with_label(tr("display-wallpaper-separate"));
    separate.set_active(
        config
            .keys
            .boolean("displays", "separate-wallpapers")
            .unwrap_or(false),
    );
    body.append(&separate);
    let choices = super::placement::Choices::new("display-wallpaper-common", "");
    body.append(&super::row("display-wallpaper-for", &choices.widget));
    let path = gtk::Entry::builder()
        .hexpand(true)
        .placeholder_text(tr("path-to-image"))
        .build();
    path.set_text(&wall.image.to_string_lossy());
    let select = gtk::Button::with_label(tr("choose"));
    let owner = window.downgrade();
    let target = path.downgrade();
    select.connect_clicked(move |_| {
        let Some(window) = owner.upgrade() else {
            return;
        };
        let dialog = gtk::FileDialog::builder()
            .title(tr("desktop-image"))
            .build();
        let target = target.clone();
        dialog.open(Some(&window), gio::Cancellable::NONE, move |file| {
            if let (Some(target), Some(path)) =
                (target.upgrade(), file.ok().and_then(|file| file.path()))
            {
                target.set_text(&path.to_string_lossy());
            }
        });
    });
    let files = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    files.append(&path);
    files.append(&select);
    body.append(&files);
    let color =
        gtk::ColorDialogButton::new(Some(gtk::ColorDialog::builder().with_alpha(false).build()));
    color.set_rgba(&wall.color);
    let fit = gtk::DropDown::from_strings(&FITS.iter().map(|id| tr(id)).collect::<Vec<_>>());
    fit.set_selected(wall.fit as u32);
    let appearance = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    appearance.append(&gtk::Label::new(Some(tr("background-color"))));
    appearance.append(&color);
    appearance.append(&fit);
    body.append(&appearance);
    let loading = Rc::new(std::cell::Cell::new(false));
    let drafts = Rc::new(RefCell::new(std::collections::BTreeMap::new()));
    let current = {
        let path = path.clone();
        let color = color.clone();
        let fit = fit.clone();
        move || Wallpaper {
            enabled: true,
            image: path.text().as_str().into(),
            color: color.rgba(),
            fit: (fit.selected() as usize).min(FITS.len() - 1),
        }
    };
    let selected = Rc::new(RefCell::new(String::new()));
    let update = {
        let config = config.clone();
        let drafts = drafts.clone();
        let selected = selected.clone();
        let weak = Rc::downgrade(&choices);
        let path = path.clone();
        let color = color.clone();
        let fit = fit.clone();
        let loading = loading.clone();
        let current = current.clone();
        move || {
            let Some(choices) = weak.upgrade() else {
                return;
            };
            if choices.updating.get() || loading.get() {
                return;
            }
            let name = choices.selected();
            if name == *selected.borrow() {
                return;
            }
            let old = selected.replace(name.clone());
            drafts.borrow_mut().insert(old, current());
            let wallpaper = drafts.borrow().get(&name).cloned().unwrap_or_else(|| {
                Wallpaper::read(&config, (!name.is_empty()).then_some(name.as_str()))
            });
            loading.set(true);
            path.set_text(&wallpaper.image.to_string_lossy());
            color.set_rgba(&wallpaper.color);
            fit.set_selected(wallpaper.fit as u32);
            loading.set(false);
        }
    };
    choices.widget.connect_selected_notify(move |_| update());
    let weak = Rc::downgrade(&choices);
    separate.connect_toggled(move |separate| {
        if let Some(choices) = weak.upgrade() {
            if !separate.is_active() {
                choices.widget.set_selected(0);
            }
            choices.widget.set_sensitive(separate.is_active());
        }
    });
    choices.widget.set_sensitive(separate.is_active());

    let status = gtk::Label::builder().wrap(true).xalign(0.0).build();
    let save = gtk::Button::with_label(tr("display-save-wallpaper"));
    save.set_halign(gtk::Align::End);
    save.add_css_class("suggested-action");
    body.append(&save);
    body.append(&status);
    save.connect_clicked(move |_| {
        drafts
            .borrow_mut()
            .insert(selected.borrow().clone(), current());
        let result = config.update(|candidate| {
            candidate
                .keys
                .set_boolean("desktop", "wallpaper", managed.is_active());
            candidate
                .keys
                .set_boolean("displays", "separate-wallpapers", separate.is_active());
            for (name, wallpaper) in drafts.borrow().iter() {
                let group = if name.is_empty() {
                    "desktop".into()
                } else {
                    format!("wallpaper:{name}")
                };
                wallpaper.save(candidate, &group);
            }
        });
        super::saved(&status, result, &apply);
    });
    choices.watch(window, body);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::config::Options;

    #[test]
    fn reads_existing_common_background_and_a_connector_override() {
        let config = Config::load(Options {
            path: PathBuf::new(),
            settings_window: false,
            height: None,
            task_width: None,
        })
        .unwrap();
        config.keys.set_boolean("desktop", "wallpaper", true);
        config
            .keys
            .set_string("desktop", "wallpaper-image", "/pictures/shared.png");
        config.keys.set_string(
            "wallpaper:HDMI-A-1",
            "wallpaper-image",
            "/pictures/external.png",
        );
        let common = Wallpaper::read(&config, None);
        let laptop = Wallpaper::read(&config, Some("eDP-1"));
        let external = Wallpaper::read(&config, Some("HDMI-A-1"));
        assert_eq!(common.image, PathBuf::from("/pictures/shared.png"));
        assert_eq!(laptop.image, common.image);
        assert_eq!(external.image, PathBuf::from("/pictures/external.png"));
        assert!(common.enabled && laptop.enabled && external.enabled);
    }
}
