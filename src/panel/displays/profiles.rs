use super::{
    Editor, Output, confirm, connected, lock_change, output_args, randr, read_outputs, tr,
    tr_format,
};
use gtk::{gio, glib, prelude::*};
use gtk4_layer_shell::{KeyboardMode, LayerShell};
use serde::{Deserialize, Serialize};
use std::{
    cell::{Cell, RefCell},
    fs, io,
    path::PathBuf,
    rc::Rc,
    time::Duration,
};

#[derive(Deserialize, Serialize)]
struct Profile {
    name: String,
    outputs: Vec<Output>,
    #[serde(default)]
    automatic: bool,
    #[serde(default)]
    automatic_confirmed: bool,
}

fn profile_path() -> PathBuf {
    glib::user_config_dir().join("labwc-panel/display-profiles.json")
}

fn load() -> Result<Vec<Profile>, String> {
    match fs::read(profile_path()) {
        Ok(data) => serde_json::from_slice(&data).map_err(|error| error.to_string()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error.to_string()),
    }
}

fn store(profiles: &[Profile]) -> Result<(), String> {
    let path = profile_path();
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    }
    let data = serde_json::to_vec_pretty(profiles).map_err(|error| error.to_string())?;
    gio::File::for_path(path)
        .replace_contents(
            &data,
            None,
            false,
            gio::FileCreateFlags::PRIVATE | gio::FileCreateFlags::REPLACE_DESTINATION,
            None::<&gio::Cancellable>,
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn same_display(a: &Output, b: &Output) -> bool {
    a.name == b.name
        && match (a.description.as_deref(), b.description.as_deref()) {
            (Some(left), Some(right)) if !left.is_empty() && !right.is_empty() => left == right,
            _ => true,
        }
}

fn same_topology(left: &[Output], right: &[Output]) -> bool {
    left.len() == right.len()
        && left.iter().all(|left| {
            right
                .iter()
                .any(|right| left.name == right.name && left.description == right.description)
        })
}

fn configure_automatic(name: &str, enabled: bool) -> Result<(), String> {
    let _lock = lock_change()?;
    let mut all =
        load().map_err(|error| tr_format("display-profile-load-error", &[("error", error)]))?;
    let index = all
        .iter()
        .position(|profile| profile.name == name)
        .ok_or(tr("display-profile-unavailable"))?;
    if enabled {
        let outputs = all[index].outputs.clone();
        for profile in &mut all {
            if profile.name != name && same_topology(&profile.outputs, &outputs) {
                profile.automatic = false;
                profile.automatic_confirmed = false;
            }
        }
    }
    all[index].automatic = enabled;
    all[index].automatic_confirmed = false;
    store(&all).map_err(|error| tr_format("display-profile-save-error", &[("error", error)]))
}

fn commands(
    current: &[Output],
    desired: &[Output],
    restoring: bool,
) -> Result<Vec<String>, &'static str> {
    if !restoring
        && desired
            .iter()
            .filter(|output| output.enabled)
            .any(|wanted| !current.iter().any(|live| same_display(live, wanted)))
    {
        return Err("display-profile-missing-output");
    }
    let mut args = Vec::new();
    let mut active = false;
    for live in current {
        let wanted = desired.iter().find(|other| same_display(live, other));
        match wanted {
            Some(wanted) if wanted.enabled => {
                active = true;
                let target = wanted.restore_args(true, true)?;
                if !live.enabled || live.restore_args(true, true).as_ref().ok() != Some(&target) {
                    args.extend(target);
                }
            }
            None if restoring => active |= live.enabled,
            _ if live.enabled => {
                args.extend(output_args(&live.name));
                args.push("--off".into());
            }
            _ => {}
        }
    }
    if !active {
        return Err("display-last-active");
    }
    // Check that every currently enabled output we would touch can be restored.
    if !restoring && !args.is_empty() {
        for live in current.iter().filter(|output| output.enabled) {
            live.restore_args(true, true)?;
        }
    }
    Ok(args)
}

async fn save(name: String) -> Result<&'static str, String> {
    let _lock = lock_change()?;
    let mut all =
        load().map_err(|error| tr_format("display-profile-load-error", &[("error", error)]))?;
    if all.iter().any(|profile| profile.name == name) {
        return Err(tr("display-profile-name-exists").into());
    }
    let mut outputs = read_outputs().await?;
    if !outputs.iter().any(|output| output.enabled) {
        return Err(tr("display-last-active").into());
    }
    for output in &mut outputs {
        output.restore_args(true, true).map_err(tr)?;
        output.modes.retain(|mode| mode.current);
    }
    all.push(Profile {
        name,
        outputs,
        automatic: false,
        automatic_confirmed: false,
    });
    store(&all).map_err(|error| tr_format("display-profile-save-error", &[("error", error)]))?;
    Ok("display-profile-saved")
}

async fn apply(editor: &Editor, name: &str) -> Result<&'static str, String> {
    let _lock = lock_change()?;
    let all =
        load().map_err(|error| tr_format("display-profile-load-error", &[("error", error)]))?;
    let profile = all
        .iter()
        .find(|profile| profile.name == name)
        .ok_or(tr("display-profile-unavailable"))?;
    let previous = read_outputs().await?;
    let args = commands(&previous, &profile.outputs, false).map_err(tr)?;
    if args.is_empty() {
        return Ok("display-no-changes");
    }
    randr(&args).await?;
    if editor.host.confirm().await {
        return Ok("display-applied");
    }
    rollback(&previous).await
}

async fn rollback(previous: &[Output]) -> Result<&'static str, String> {
    async {
        let current = read_outputs().await?;
        let restore = commands(&current, previous, true).map_err(tr)?;
        if !restore.is_empty() {
            randr(&restore).await?;
        }
        Ok("display-reverted")
    }
    .await
    .map_err(|error: String| tr_format("display-revert-failed", &[("error", error)]))
}

struct Automatic {
    revision: Cell<u64>,
    busy: Cell<bool>,
    window: glib::WeakRef<gtk::Window>,
}

pub(super) fn watch(window: &gtk::Window) -> Result<connected::Watch, Box<dyn std::error::Error>> {
    let automatic = Rc::new(Automatic {
        revision: Cell::new(0),
        busy: Cell::new(false),
        window: window.downgrade(),
    });
    connected::Watch::new(move || automatic.schedule())
}

impl Automatic {
    fn schedule(self: &Rc<Self>) {
        let revision = self.revision.get().wrapping_add(1);
        self.revision.set(revision);
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(700), move || {
            let Some(state) = weak.upgrade() else {
                return;
            };
            if state.revision.get() != revision || state.busy.replace(true) {
                return;
            }
            glib::spawn_future_local(async move {
                if let Err(error) = state.apply(revision).await {
                    eprintln!("Display profiles: {error}");
                }
                state.busy.set(false);
                if state.revision.get() != revision {
                    state.schedule();
                }
            });
        });
    }

    async fn apply(&self, revision: u64) -> Result<(), String> {
        if !load()?.iter().any(|profile| profile.automatic) {
            return Ok(());
        }
        let _lock = lock_change()?;
        let previous = read_outputs().await?;
        if self.revision.get() != revision {
            return Ok(());
        }
        let mut all = load()?;
        let Some(index) = all
            .iter()
            .position(|profile| profile.automatic && same_topology(&profile.outputs, &previous))
        else {
            return Ok(());
        };

        let args = commands(&previous, &all[index].outputs, false).map_err(tr)?;
        if args.is_empty() {
            return Ok(());
        }
        randr(&args).await?;
        if !all[index].automatic_confirmed {
            if let Some(window) = self.window.upgrade() {
                window.set_keyboard_mode(KeyboardMode::None);
            }
            let accepted = self.revision.get() == revision && confirm(None).await;
            if !accepted || self.revision.get() != revision {
                rollback(&previous).await?;
                return Ok(());
            }
            all[index].automatic_confirmed = true;
            store(&all)?;
        }
        Ok(())
    }
}

pub(super) struct Menu {
    names: RefCell<Vec<(String, bool)>>,
    selector: gtk::DropDown,
    apply: gtk::Button,
    automatic: gtk::CheckButton,
    updating: Cell<bool>,
    load_error: gtk::Label,
    editor: std::rc::Weak<Editor>,
}

impl Menu {
    pub(super) fn reload(&self) {
        let selected = self
            .names
            .borrow()
            .get(self.selector.selected() as usize)
            .map(|(name, _)| name.clone());
        let names = match load() {
            Ok(all) => {
                self.load_error.set_visible(false);
                all.into_iter()
                    .map(|profile| (profile.name, profile.automatic))
                    .collect::<Vec<_>>()
            }
            Err(error) => {
                self.load_error.set_text(&tr_format(
                    "display-profile-load-error",
                    &[("error", error)],
                ));
                self.load_error.set_visible(true);
                Vec::new()
            }
        };
        let model = gtk::StringList::new(&[]);
        for (name, _) in &names {
            model.append(name);
        }
        self.updating.set(true);
        self.selector.set_model(Some(&model));
        self.selector.set_selected(
            names
                .iter()
                .position(|(name, _)| Some(name) == selected.as_ref())
                .unwrap_or(0) as u32,
        );
        self.selector.set_visible(!names.is_empty());
        self.apply.set_visible(!names.is_empty());
        self.automatic.set_visible(!names.is_empty());
        self.names.replace(names);
        self.sync_automatic();
    }

    fn sync_automatic(&self) {
        self.updating.set(true);
        let enabled = self
            .names
            .borrow()
            .get(self.selector.selected() as usize)
            .is_some_and(|(_, enabled)| *enabled);
        self.automatic.set_active(enabled);
        self.updating.set(false);
    }
}

pub(super) fn attach(section: &gtk::Box, editor: &Rc<Editor>) -> Rc<Menu> {
    let selector = gtk::DropDown::from_strings(&[]);
    selector.set_hexpand(true);
    selector.update_property(&[gtk::accessible::Property::Label(tr("display-profiles"))]);
    let apply_button = gtk::Button::with_label(tr("display-profile-use"));
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    line.append(&selector);
    line.append(&apply_button);
    section.append(&line);
    let automatic = gtk::CheckButton::with_label(tr("display-profile-automatic"));
    section.append(&automatic);
    let load_error = gtk::Label::builder()
        .wrap(true)
        .max_width_chars(32)
        .xalign(0.0)
        .build();
    load_error.add_css_class("error");
    section.append(&load_error);

    let save_box = gtk::Expander::new(Some(tr("display-profile-save-current")));
    let entry = gtk::Entry::builder()
        .placeholder_text(tr("display-profile-name"))
        .max_length(48)
        .width_chars(15)
        .hexpand(true)
        .build();
    let save_button = gtk::Button::with_label(tr("display-profile-save"));
    save_button.set_sensitive(false);
    let naming = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    naming.append(&entry);
    naming.append(&save_button);
    save_box.set_child(Some(&naming));
    section.append(&save_box);

    editor
        .refresh
        .bind_property("sensitive", section, "sensitive")
        .sync_create()
        .build();
    let menu = Rc::new(Menu {
        names: RefCell::new(Vec::new()),
        selector,
        apply: apply_button,
        automatic,
        updating: Cell::new(false),
        load_error,
        editor: Rc::downgrade(editor),
    });
    menu.reload();

    let state = Rc::downgrade(&menu);
    menu.selector.connect_selected_notify(move |_| {
        if let Some(menu) = state.upgrade().filter(|menu| !menu.updating.get()) {
            menu.sync_automatic();
        }
    });
    let state = Rc::downgrade(&menu);
    menu.automatic.connect_toggled(move |control| {
        let Some(menu) = state.upgrade().filter(|menu| !menu.updating.get()) else {
            return;
        };
        let selected = menu
            .names
            .borrow()
            .get(menu.selector.selected() as usize)
            .cloned();
        if let Some((name, _)) = selected {
            if let Err(error) = configure_automatic(&name, control.is_active())
                && let Some(editor) = menu.editor.upgrade()
            {
                editor.show_status(&error, true);
            }
            menu.reload();
        }
    });

    let state = Rc::downgrade(&menu);
    menu.apply.connect_clicked(move |_| {
        let Some(menu) = state.upgrade() else {
            return;
        };
        let Some(editor) = menu.editor.upgrade() else {
            return;
        };
        let Some((name, _)) = menu
            .names
            .borrow()
            .get(menu.selector.selected() as usize)
            .cloned()
        else {
            return;
        };
        let owner = editor.clone();
        editor.run(async move { apply(&owner, &name).await });
    });

    let control = save_button.downgrade();
    entry.connect_changed(move |entry| {
        if let Some(button) = control.upgrade() {
            button.set_sensitive(!entry.text().trim().is_empty());
        }
    });
    let control = save_button.downgrade();
    entry.connect_activate(move |_| {
        if let Some(button) = control.upgrade().filter(|button| button.is_sensitive()) {
            button.emit_clicked();
        }
    });
    let input = entry.downgrade();
    let expander = save_box.downgrade();
    let state = Rc::downgrade(&menu);
    save_button.connect_clicked(move |_| {
        let Some(menu) = state.upgrade() else {
            return;
        };
        let Some(editor) = menu.editor.upgrade() else {
            return;
        };
        let Some(entry) = input.upgrade() else {
            return;
        };
        let name = entry.text().trim().to_owned();
        if name.is_empty() {
            return;
        }
        let expander = expander.clone();
        editor.run(async move {
            let result = save(name).await?;
            entry.set_text("");
            if let Some(expander) = expander.upgrade() {
                expander.set_expanded(false);
            }
            menu.reload();
            Ok(result)
        });
    });
    menu
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::displays::tests::displays;

    #[test]
    fn automatic_profiles_match_connected_monitors_even_when_outputs_are_disabled() {
        let mut live = displays();
        let saved = displays();
        live[1].enabled = false;
        live.swap(0, 1);
        assert!(same_topology(&live, &saved));

        let laptop = &saved[..1];
        assert!(same_topology(laptop, &live[1..2]));
        assert!(!same_topology(laptop, &live));

        live[0].description = Some("Different monitor".into());
        assert!(!same_topology(&live, &saved));
    }

    #[test]
    fn applies_a_laptop_profile_with_an_external_screen_connected_and_restores_both() {
        let previous = displays();
        let laptop = vec![previous[0].clone()];
        assert_eq!(
            commands(&previous, &laptop, false).unwrap(),
            ["--output", "HDMI-A-1", "--off"],
        );
        let mut current = previous.clone();
        current[1].enabled = false;
        assert!(
            commands(&current, &previous, true)
                .unwrap()
                .contains(&"--on".into())
        );
        assert_eq!(commands(&current, &laptop, false), Ok(Vec::new()));
    }

    #[test]
    fn refuses_a_missing_required_monitor_and_keeps_a_new_monitor_during_rollback() {
        let previous = displays();
        let mut external_only = previous.clone();
        external_only[0].enabled = false;
        assert_eq!(
            commands(&previous[..1], &external_only, false),
            Err("display-profile-missing-output"),
        );
        let mut current = previous.clone();
        current[1].description = Some("Different monitor".into());
        let mut restore = external_only;
        restore[1].description = Some("Original monitor".into());
        assert!(
            commands(&current, &restore, true)
                .unwrap()
                .iter()
                .all(|arg| arg != "HDMI-A-1")
        );
    }
}
