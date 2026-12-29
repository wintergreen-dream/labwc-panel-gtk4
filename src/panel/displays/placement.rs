use super::{Config, profiles, row, saved, tr, wallpaper};
use gtk::{gdk, gio, glib, prelude::*};
use gtk4_layer_shell::{KeyboardMode, LayerShell};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

fn active(model: &gio::ListModel) -> impl Iterator<Item = gdk::Monitor> + '_ {
    model.iter::<gdk::Monitor>().flatten().filter(|monitor| {
        let geometry = monitor.geometry();
        monitor.is_valid() && geometry.width() > 0 && geometry.height() > 0
    })
}

#[derive(Clone, Debug, PartialEq)]
struct Mirror {
    source: String,
    target: String,
}

struct Topology {
    monitors: gio::ListModel,
    window: glib::WeakRef<gtk::Window>,
    panel_output_changed: Box<dyn Fn(Option<&str>)>,
    config: Rc<Config>,
    pending: Cell<bool>,
    surfaces: RefCell<Vec<wallpaper::Surface>>,
    observed: RefCell<Vec<(gdk::Monitor, Vec<glib::SignalHandlerId>)>>,
    mirror: RefCell<Option<(Mirror, Option<gio::Subprocess>)>>,
    _automatic_profiles: Option<super::connected::Watch>,
}

#[derive(Clone)]
pub(in crate::panel) struct Runtime(Rc<Topology>);

impl Runtime {
    pub fn new(
        display: &gdk::Display, window: &gtk::Window, config: Rc<Config>,
        panel_output_changed: impl Fn(Option<&str>) + 'static,
    ) -> Self {
        let runtime = Rc::new(Topology {
            monitors: display.monitors(),
            window: window.downgrade(),
            panel_output_changed: Box::new(panel_output_changed),
            config,
            pending: Cell::new(false),
            surfaces: RefCell::new(Vec::new()),
            observed: RefCell::new(Vec::new()),
            mirror: RefCell::new(None),
            _automatic_profiles: profiles::watch(window)
                .map_err(|error| eprintln!("Display profiles: {error}"))
                .ok(),
        });
        let weak = Rc::downgrade(&runtime);
        runtime.monitors.connect_items_changed(move |_, _, _, _| {
            if let Some(runtime) = weak.upgrade() {
                runtime.schedule();
            }
        });
        Self(runtime)
    }

    pub fn sync(&self) {
        self.0.sync();
    }

    pub fn recover_panel(&self) {
        self.0.schedule();
    }
}

impl Topology {
    fn schedule(self: &Rc<Self>) {
        if self.pending.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(180), move || {
            if let Some(topology) = weak.upgrade() {
                topology.pending.set(false);
                topology.sync();
            }
        });
    }

    fn sync(self: &Rc<Self>) {
        let monitors: Vec<_> = active(&self.monitors).collect();
        let topology_changed = self.watch_changes(&monitors);
        let by_connector = |name: &str| {
            monitors
                .iter()
                .find(|monitor| monitor.connector().as_deref() == Some(name))
        };
        let config = &self.config;
        let source = config.get("displays", "mirror-source", "");
        let target = config.get("displays", "mirror-target", "");
        let mirror = (!source.is_empty()
            && source != target
            && by_connector(&source).is_some()
            && by_connector(&target).is_some())
        .then_some(Mirror { source, target });
        let mirrored = self.sync_mirror(mirror);

        if let Some(window) = self.window.upgrade() {
            let preferred = config.get("displays", "panel-output", "");
            let monitor = match mirrored {
                Some(mirror) if preferred.is_empty() || preferred == mirror.target => {
                    by_connector(&mirror.source)
                }
                _ => by_connector(&preferred),
            };
            // When the preferred monitor disappears, retain the panel on an active output.
            let monitor = monitor.or_else(|| monitors.first());
            if window.monitor().as_ref() != monitor {
                window.set_keyboard_mode(KeyboardMode::None);
                window.set_monitor(monitor);
            }
            let connector = monitor.and_then(|monitor| monitor.connector());
            (self.panel_output_changed)(connector.as_deref());
            if !monitors.is_empty() && !window.is_visible() {
                window.present();
            }
        }

        let mut surfaces = self.surfaces.borrow_mut();
        if topology_changed {
            // A display change may close even a surviving monitor's layer surface.
            surfaces.clear();
        }
        surfaces.retain(|surface| surface.visible() && monitors.contains(&surface.monitor));
        let separate = config
            .keys
            .boolean("displays", "separate-wallpapers")
            .unwrap_or(false);
        for monitor in &monitors {
            let connector = monitor.connector();
            let options =
                wallpaper::Wallpaper::read(config, connector.as_deref().filter(|_| separate));
            let existing = surfaces
                .iter()
                .position(|surface| &surface.monitor == monitor);
            match (options.enabled, existing) {
                (true, Some(index)) => surfaces[index].update(options),
                (true, None) => {
                    let weak = Rc::downgrade(self);
                    surfaces.push(wallpaper::Surface::new(monitor, options, move || {
                        if let Some(topology) = weak.upgrade() {
                            topology.schedule();
                        }
                    }));
                }
                (false, Some(index)) => {
                    surfaces.swap_remove(index);
                }
                (false, None) => {}
            }
        }
    }

    fn watch_changes(self: &Rc<Self>, monitors: &[gdk::Monitor]) -> bool {
        let mut observed = self.observed.borrow_mut();
        let changed = monitors.len() != observed.len()
            || observed
                .iter()
                .any(|(monitor, _)| !monitors.contains(monitor));
        observed.retain_mut(|(monitor, signals)| {
            if monitors.contains(monitor) {
                return true;
            }
            for signal in signals.drain(..) {
                monitor.disconnect(signal);
            }
            false
        });
        for monitor in monitors {
            if observed.iter().any(|(known, _)| known == monitor) {
                continue;
            }
            let weak = Rc::downgrade(self);
            let changed = move |_: &gdk::Monitor| {
                if let Some(topology) = weak.upgrade() {
                    topology.schedule();
                }
            };
            observed.push((
                monitor.clone(),
                vec![
                    monitor.connect_geometry_notify(changed.clone()),
                    monitor.connect_scale_factor_notify(changed.clone()),
                    monitor.connect_invalidate(changed),
                ],
            ));
        }
        changed
    }

    fn sync_mirror(self: &Rc<Self>, wanted: Option<Mirror>) -> Option<Mirror> {
        let mut running = self.mirror.borrow_mut();
        if running.as_ref().map(|(mirror, _)| mirror) == wanted.as_ref() {
            return wanted.filter(|_| running.as_ref().is_some_and(|(_, child)| child.is_some()));
        }
        if let Some((_, Some(process))) = running.take() {
            process.force_exit();
        }
        let wanted = wanted?;
        let args = [
            "wl-mirror",
            "--fullscreen-output",
            &wanted.target,
            &wanted.source,
        ]
        .map(std::ffi::OsStr::new);
        match gio::Subprocess::newv(&args, gio::SubprocessFlags::NONE) {
            Ok(process) => {
                let child = process.clone();
                let weak = Rc::downgrade(self);
                glib::spawn_future_local(async move {
                    if let Err(error) = child.wait_check_future().await
                        && !child.has_signaled()
                    {
                        eprintln!("wl-mirror: {error}");
                    }
                    if let Some(topology) = weak.upgrade() {
                        let mut running = topology.mirror.borrow_mut();
                        if let Some((_, process)) = running.as_mut()
                            && process.as_ref() == Some(&child)
                        {
                            *process = None;
                            topology.schedule();
                        }
                    }
                });
                running.replace((wanted.clone(), Some(process)));
                Some(wanted)
            }
            Err(error) => {
                eprintln!("wl-mirror: {error}");
                None
            }
        }
    }
}

impl Drop for Topology {
    fn drop(&mut self) {
        if let Some((_, Some(process))) = self.mirror.get_mut().take() {
            process.force_exit();
        }
        for (monitor, signals) in self.observed.get_mut().drain(..) {
            for signal in signals {
                monitor.disconnect(signal);
            }
        }
    }
}

pub(super) struct Choices {
    placeholder: &'static str,
    names: RefCell<Vec<String>>,
    pub widget: gtk::DropDown,
    pub updating: Cell<bool>,
}

impl Choices {
    pub fn new(placeholder: &'static str, selected: &str) -> Rc<Self> {
        let mut names = vec![String::new()];
        let model = gtk::StringList::new(&[tr(placeholder)]);
        if !selected.is_empty() {
            names.push(selected.to_owned());
            model.append(selected);
        }
        let widget = gtk::DropDown::new(Some(model), None::<gtk::Expression>);
        widget.set_selected((names.len() - 1) as u32);
        Rc::new(Self {
            placeholder,
            names: RefCell::new(names),
            widget,
            updating: Cell::new(false),
        })
    }

    pub fn selected(&self) -> String {
        self.names
            .borrow()
            .get(self.widget.selected() as usize)
            .cloned()
            .unwrap_or_default()
    }

    pub fn watch(self: &Rc<Self>, window: &gtk::Window, body: &gtk::Box) {
        let monitors = WidgetExt::display(window).monitors();
        self.refresh(&monitors);
        let weak = Rc::downgrade(self);
        monitors.connect_items_changed(move |monitors, _, _, _| {
            if let Some(choices) = weak.upgrade() {
                choices.refresh(monitors);
            }
        });
        let choices = self.clone();
        body.connect_map(move |body| choices.refresh(&body.display().monitors()));
    }

    fn refresh(&self, monitors: &gio::ListModel) {
        let selected = self.selected();
        let mut names = vec![String::new()];
        names.extend(
            active(monitors).filter_map(|monitor| monitor.connector().map(|name| name.to_string())),
        );
        if !selected.is_empty() && !names.contains(&selected) {
            names.push(selected.clone());
        }
        names.sort_unstable();
        names.dedup();
        let model = gtk::StringList::new(&[tr(self.placeholder)]);
        for name in names.iter().skip(1) {
            model.append(name);
        }
        let position = names.iter().position(|name| name == &selected).unwrap_or(0);
        self.updating.set(true);
        self.names.replace(names);
        self.widget.set_model(Some(&model));
        self.widget.set_selected(position as u32);
        self.updating.set(false);
    }
}

pub(super) fn settings(
    body: &gtk::Box,
    config: Rc<Config>,
    window: &gtk::Window,
    apply: impl Fn() + 'static,
) {
    let panel = Choices::new(
        "display-panel-automatic",
        &config.get("displays", "panel-output", ""),
    );
    body.append(&row("display-panel-output", &panel.widget));
    let source = Choices::new(
        "display-mirror-off",
        &config.get("displays", "mirror-source", ""),
    );
    let target = Choices::new(
        "display-mirror-off",
        &config.get("displays", "mirror-target", ""),
    );
    body.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    body.append(&row("display-mirror-source", &source.widget));
    body.append(&row("display-mirror-target", &target.widget));

    let hint = gtk::Label::builder()
        .label(tr("display-mirror-hint"))
        .wrap(true)
        .xalign(0.0)
        .build();
    hint.add_css_class("dim-label");
    body.append(&hint);
    let status = gtk::Label::builder().wrap(true).xalign(0.0).build();
    let save = gtk::Button::with_label(tr("apply"));
    save.set_halign(gtk::Align::End);
    save.add_css_class("suggested-action");
    body.append(&save);
    body.append(&status);
    for choice in [&panel, &source, &target] {
        choice.watch(window, body);
    }
    save.connect_clicked(move |_| {
        let panel = panel.selected();
        let source = source.selected();
        let target = target.selected();
        if !source.is_empty() && !target.is_empty() {
            if source == target {
                status.set_text(tr("display-mirror-distinct"));
                status.add_css_class("error");
                return;
            }
            if glib::find_program_in_path("wl-mirror").is_none() {
                status.set_text(tr("display-mirror-missing"));
                status.add_css_class("error");
                return;
            }
        }
        let result = config.update(|candidate| {
            candidate
                .keys
                .set_string("displays", "panel-output", &panel);
            candidate
                .keys
                .set_string("displays", "mirror-source", &source);
            candidate
                .keys
                .set_string("displays", "mirror-target", &target);
        });
        saved(&status, result, &apply);
    });
}
