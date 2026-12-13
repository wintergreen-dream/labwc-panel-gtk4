mod connected;
mod indicator;
mod placement;
mod wallpaper;
pub(super) use placement::Runtime;
mod profiles;
pub use indicator::button as indicator;

use super::config::Config;
use super::i18n::{message as tr_format, text as tr};
use futures_util::future::{Either, select};
use gtk::{gio, glib, prelude::*};
use serde::{Deserialize, Serialize};
use std::{
    cell::{Cell, RefCell},
    ffi::OsStr,
    fs::{File, OpenOptions},
    os::unix::fs::OpenOptionsExt,
    rc::Rc,
    time::Duration,
};

const CONFIRM_TIME: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
struct Output {
    name: String,
    description: Option<String>,
    enabled: bool,
    scale: Option<f64>,
    position: Option<Position>,
    transform: Option<String>,
    adaptive_sync: Option<bool>,
    modes: Vec<Mode>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
struct Position {
    x: i32,
    y: i32,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
struct Mode {
    width: u32,
    height: u32,
    refresh: f64,
    current: bool,
    preferred: bool,
}

impl Output {
    fn label(&self) -> String {
        match self.description.as_deref() {
            Some(description) if !description.is_empty() && description != self.name => {
                format!("{description} · {}", self.name)
            }
            _ => self.name.clone(),
        }
    }

    fn percent(&self) -> f64 {
        self.scale
            .map_or(100.0, |scale| (scale * 1000.0).round() / 10.0)
    }

    fn mode(&self) -> Option<&Mode> {
        self.modes.iter().find(|mode| mode.current)
    }

    fn restore_args(&self, turning_off: bool, moving: bool) -> Result<Vec<String>, &'static str> {
        let mut args = output_args(&self.name);
        if !self.enabled {
            args.push("--off".into());
            return Ok(args);
        }
        if turning_off || moving {
            let pos = self.position.as_ref().ok_or("display-restore-incomplete")?;
            args.extend(["--pos".into(), format!("{},{}", pos.x, pos.y)]);
        }
        let scale = self.scale.ok_or("display-restore-incomplete")?;
        args.extend(["--scale".into(), scale.to_string()]);
        if turning_off {
            let mode = self.mode().ok_or("display-restore-incomplete")?;
            let transform = self
                .transform
                .as_ref()
                .ok_or("display-restore-incomplete")?;
            args.extend([
                "--on".into(),
                "--mode".into(),
                format!("{}x{}@{:.3}Hz", mode.width, mode.height, mode.refresh),
                "--transform".into(),
                transform.clone(),
            ]);
            if let Some(sync) = self.adaptive_sync {
                args.extend([
                    "--adaptive-sync".into(),
                    if sync { "enabled" } else { "disabled" }.into(),
                ]);
            }
        }
        Ok(args)
    }
}

fn output_args(name: &str) -> Vec<String> {
    vec!["--output".into(), name.into()]
}

const PLACEMENTS: [(&str, &str); 5] = [
    ("display-current-position", ""),
    ("display-right-of", "--right-of"),
    ("display-left-of", "--left-of"),
    ("display-above", "--above"),
    ("display-below", "--below"),
];

struct Change {
    apply: Vec<String>,
    restore: Vec<String>,
}

fn plan(
    outputs: &[Output],
    selected: usize,
    enabled: bool,
    percent: f64,
    placement: usize,
    reference: Option<&str>,
) -> Result<Option<Change>, &'static str> {
    let output = &outputs[selected];
    let other_active = outputs
        .iter()
        .any(|other| other.enabled && other.name != output.name);
    let turning_off = !enabled && output.enabled;
    if turning_off && !other_active {
        return Err("display-last-active");
    }
    let movement = PLACEMENTS[placement].1;
    let reference = reference.filter(|name| {
        outputs
            .iter()
            .any(|other| other.enabled && other.name == *name && other.name != output.name)
    });
    let movement = if !output.enabled && movement.is_empty() {
        "--right-of"
    } else {
        movement
    };
    let moving = enabled && !movement.is_empty() && reference.is_some();
    let scaling = enabled && (!output.enabled || (output.percent() - percent).abs() > 0.05);
    if enabled == output.enabled && !scaling && !moving {
        return Ok(None);
    }
    let mut apply = output_args(&output.name);
    if enabled != output.enabled {
        apply.push(if enabled { "--on" } else { "--off" }.into());
    }
    if scaling {
        apply.extend(["--scale".into(), (percent / 100.0).to_string()]);
    }
    if let Some(reference) = reference.filter(|_| moving) {
        apply.extend([movement.into(), reference.into()]);
    }
    let restore = output.restore_args(turning_off, moving)?;
    Ok(Some(Change { apply, restore }))
}

async fn randr(args: &[String]) -> Result<String, String> {
    let argv: Vec<_> = std::iter::once(OsStr::new("wlr-randr"))
        .chain(args.iter().map(OsStr::new))
        .collect();
    let process = gio::Subprocess::newv(
        &argv,
        gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_PIPE,
    )
    .map_err(|error| error.to_string())?;
    let timeout = glib::timeout_future_seconds(5);
    match select(process.communicate_utf8_future(None), timeout).await {
        Either::Left((result, _)) => {
            let (stdout, stderr) = result.map_err(|error| error.to_string())?;
            if process.is_successful() {
                Ok(stdout.unwrap_or_default().to_string())
            } else {
                let details = stderr.unwrap_or_default().trim().to_owned();
                if details.is_empty() {
                    Err(tr("display-command-failed").to_owned())
                } else {
                    Err(details)
                }
            }
        }
        Either::Right(_) => {
            process.force_exit();
            Err(tr("display-command-timeout").into())
        }
    }
}

async fn read_outputs() -> Result<Vec<Output>, String> {
    if glib::find_program_in_path("wlr-randr").is_none() {
        return Err(tr("display-backend-missing").into());
    }
    let json = randr(&["--json".into()]).await?;
    let mut outputs: Vec<Output> =
        serde_json::from_str(&json).map_err(|error| error.to_string())?;
    outputs.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(outputs)
}

async fn confirm(window: Option<&gtk::Window>) -> bool {
    let dialog = gtk::AlertDialog::builder()
        .message(tr("display-confirm"))
        .detail(&tr_format(
            "display-confirm-detail",
            &[("seconds", CONFIRM_TIME.as_secs().to_string())],
        ))
        .buttons([tr("display-revert"), tr("display-keep")])
        .cancel_button(0)
        .default_button(0)
        .modal(true)
        .build();
    match select(
        dialog.choose_future(window),
        glib::timeout_future(CONFIRM_TIME),
    )
    .await
    {
        Either::Left((Ok(1), _)) => true,
        _ => false,
    }
}

// Both the standalone settings process and the panel use this lock during confirmation.
fn lock_change() -> Result<File, String> {
    use rustix::{
        fs::{FlockOperation, flock},
        io::Errno,
    };

    let report = |error: String| tr_format("display-lock-failed", &[("error", error)]);
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(glib::user_runtime_dir().join("labwc-panel-display-change.lock"))
        .map_err(|error| report(error.to_string()))?;
    flock(&file, FlockOperation::NonBlockingLockExclusive).map_err(|error| {
        if error == Errno::WOULDBLOCK {
            tr("display-change-in-progress").into()
        } else {
            report(error.to_string())
        }
    })?;
    Ok(file)
}

enum Host {
    Settings(glib::WeakRef<gtk::Window>),
    Indicator(glib::WeakRef<gtk::Popover>),
}

impl Host {
    async fn confirm(&self) -> bool {
        match self {
            Self::Settings(window) => match window.upgrade() {
                Some(window) => confirm(Some(&window)).await,
                None => false,
            },
            Self::Indicator(popup) => {
                if let Some(popup) = popup.upgrade() {
                    let tray = super::tray::enclosing_popup(&popup);
                    popup.popdown();
                    if let Some(tray) = tray {
                        tray.popdown();
                    }
                }
                // Let labwc release the panel's layer-shell keyboard grab.
                glib::timeout_future(Duration::from_millis(100)).await;
                confirm(None).await
            }
        }
    }

    fn compact(&self) -> bool {
        matches!(self, Self::Indicator(_))
    }
}

struct Editor {
    host: Host,
    outputs: RefCell<Vec<Output>>,
    busy: Cell<bool>,
    updating: Cell<bool>,
    selector: gtk::DropDown,
    enabled: gtk::Switch,
    scale: gtk::SpinButton,
    placement: gtk::DropDown,
    reference: gtk::DropDown,
    form: gtk::Box,
    status: gtk::Label,
    details: gtk::Label,
    refresh: gtk::Button,
    apply: gtk::Button,
}

impl Editor {
    fn set_busy(&self, busy: bool) {
        self.busy.set(busy);
        self.selector.set_sensitive(!busy);
        self.form.set_sensitive(!busy);
        self.refresh.set_sensitive(!busy);
        self.update_controls();
    }

    fn show_status(&self, message: &str, error: bool) {
        if error {
            self.status.add_css_class("error");
        } else {
            self.status.remove_css_class("error");
        }
        self.status.set_text(message);
    }

    fn set_outputs(&self, outputs: Vec<Output>) {
        if *self.outputs.borrow() == outputs {
            return;
        }
        let previous = self
            .outputs
            .borrow()
            .get(self.selector.selected() as usize)
            .map(|output| output.name.clone());
        let labels = gtk::StringList::new(&[]);
        for output in &outputs {
            if self.host.compact() {
                labels.append(&output.name);
            } else {
                labels.append(&output.label());
            }
        }
        let selected = outputs
            .iter()
            .position(|output| Some(&output.name) == previous.as_ref())
            .or_else(|| outputs.iter().position(|output| output.enabled));
        self.updating.set(true);
        self.outputs.replace(outputs);
        self.selector.set_model(Some(&labels));
        self.selector
            .set_selected(selected.map_or(0, |index| index as u32));
        self.updating.set(false);
        self.select_output();
    }

    fn select_output(&self) {
        if self.updating.get() {
            return;
        }
        let outputs = self.outputs.borrow();
        let selected = outputs.get(self.selector.selected() as usize);
        self.form.set_visible(selected.is_some());
        self.selector.set_visible(selected.is_some());
        self.updating.set(true);
        if let Some(output) = selected {
            self.enabled.set_active(output.enabled);
            let percent = output.percent();
            self.scale.set_range(percent.min(50.0), percent.max(400.0));
            self.scale.set_value(percent);
            self.placement.set_selected(0);
            let labels = gtk::StringList::new(&[]);
            for other in outputs
                .iter()
                .filter(|other| other.enabled && other.name != output.name)
            {
                if self.host.compact() {
                    labels.append(&other.name);
                } else {
                    labels.append(&other.label());
                }
            }
            self.reference.set_model(Some(&labels));
            self.reference.set_selected(0);
            let details = match (output.mode(), &output.position) {
                (Some(mode), Some(pos)) => tr_format(
                    "display-current-mode",
                    &[
                        ("resolution", format!("{} × {}", mode.width, mode.height)),
                        ("position", format!("{}, {}", pos.x, pos.y)),
                    ],
                ),
                _ => String::new(),
            };
            let details = if self.host.compact() && !details.is_empty() {
                match output
                    .description
                    .as_deref()
                    .filter(|text| !text.is_empty())
                {
                    Some(description) => format!("{description}\n{details}"),
                    None => details,
                }
            } else {
                details
            };
            self.details.set_text(&details);
            self.details.set_visible(!details.is_empty());
        }
        self.updating.set(false);
        drop(outputs);
        self.update_controls();
    }

    fn update_controls(&self) {
        if self.updating.get() {
            return;
        }
        let outputs = self.outputs.borrow();
        let output = outputs.get(self.selector.selected() as usize);
        let enabled = self.enabled.is_active();
        let other_active = output.is_some_and(|output| {
            outputs
                .iter()
                .any(|other| other.enabled && output.name != other.name)
        });
        self.enabled
            .set_sensitive(other_active || output.is_some_and(|output| !output.enabled));
        self.enabled
            .set_tooltip_text((!other_active && enabled).then(|| tr("display-last-active")));
        self.scale.set_sensitive(enabled);
        self.placement.set_sensitive(enabled && other_active);
        self.reference
            .set_sensitive(enabled && other_active && self.placement.selected() != 0);
        self.apply
            .set_sensitive(!self.busy.get() && output.is_some());
    }

    fn run(
        self: &Rc<Self>,
        operation: impl Future<Output = Result<&'static str, String>> + 'static,
    ) {
        if self.busy.get() {
            return;
        }
        self.set_busy(true);
        self.show_status("", false);
        let editor = self.clone();
        glib::spawn_future_local(async move {
            let result = operation.await;
            editor.refresh().await;
            match result {
                Ok(message) => editor.show_status(tr(message), false),
                Err(error) => editor.show_status(&error, true),
            }
            editor.set_busy(false);
        });
    }

    fn start_refresh(self: &Rc<Self>) {
        if self.busy.get() {
            return;
        }
        self.set_busy(true);
        let editor = self.clone();
        glib::spawn_future_local(async move {
            editor.refresh().await;
            editor.set_busy(false);
        });
    }

    async fn refresh(&self) {
        match read_outputs().await {
            Ok(outputs) => {
                self.show_status(
                    if outputs.is_empty() {
                        tr("display-none")
                    } else {
                        ""
                    },
                    false,
                );
                self.set_outputs(outputs);
            }
            Err(error) => {
                self.set_outputs(Vec::new());
                self.show_status(&error, true);
            }
        }
    }

    async fn apply(
        &self,
        selected: usize,
        enabled: bool,
        percent: f64,
        placement: usize,
        reference: usize,
    ) -> Result<&'static str, String> {
        let _lock = lock_change()?;
        let outputs = read_outputs().await?;
        if outputs != *self.outputs.borrow() {
            self.set_outputs(outputs);
            return Err(tr("display-state-changed").into());
        }
        let output = &outputs[selected];
        let reference = outputs
            .iter()
            .filter(|other| other.enabled && other.name != output.name)
            .nth(reference)
            .map(|other| other.name.as_str());
        let Some(change) =
            plan(&outputs, selected, enabled, percent, placement, reference).map_err(tr)?
        else {
            return Ok("display-no-changes");
        };
        randr(&change.apply).await?;
        if !enabled {
            match read_outputs().await {
                Ok(active)
                    if active
                        .iter()
                        .any(|item| item.name == output.name && item.enabled) =>
                {
                    self.set_outputs(active);
                    return Err(tr("display-output-still-active").into());
                }
                Err(error) => {
                    randr(&change.restore)
                        .await
                        .map_err(|error| tr_format("display-revert-failed", &[("error", error)]))?;
                    return Err(error);
                }
                _ => {}
            }
        }
        if self.host.confirm().await {
            return Ok("display-applied");
        }
        randr(&change.restore)
            .await
            .map_err(|error| tr_format("display-revert-failed", &[("error", error)]))?;
        Ok("display-reverted")
    }
}

fn row(label: &'static str, control: &impl IsA<gtk::Widget>) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let label = gtk::Label::new(Some(tr(label)));
    label.set_xalign(0.0);
    label.set_hexpand(true);
    label.set_wrap(true);
    control.as_ref().set_valign(gtk::Align::Center);
    row.append(&label);
    row.append(control);
    row
}

fn saved(status: &gtk::Label, result: Result<(), Box<dyn std::error::Error>>, apply: &impl Fn()) {
    match result {
        Ok(()) => {
            apply();
            status.remove_css_class("error");
            status.set_text(tr("settings-applied-and-saved"));
        }
        Err(error) => {
            status.add_css_class("error");
            status.set_text(&tr_format(
                "could-not-save-settings",
                &[("error", error.to_string())],
            ));
        }
    }
}

pub fn add_page(
    stack: &gtk::Stack,
    window: &gtk::Window,
    config: Rc<Config>,
    apply: impl Fn() + Clone + 'static,
) {
    let notebook = gtk::Notebook::new();
    notebook.set_scrollable(true);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    let wallpaper = gtk::Box::new(gtk::Orientation::Vertical, 12);
    let placement = gtk::Box::new(gtk::Orientation::Vertical, 12);
    wallpaper::settings(&wallpaper, config.clone(), window, apply.clone());
    placement::settings(&placement, config, window, apply);
    let editor = editor(&content, Host::Settings(window.downgrade()));
    for (body, title) in [
        (&content, "display-layout-tab"),
        (&wallpaper, "display-wallpaper-tab"),
        (&placement, "display-placement-tab"),
    ] {
        body.set_margin_top(12);
        body.set_margin_start(8);
        body.set_margin_end(8);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(body)
            .build();
        notebook.append_page(&scroll, Some(&gtk::Label::new(Some(tr(title)))));
    }
    stack.add_titled(&notebook, Some("displays"), tr("displays"));
    watch_hotplug(&content, &editor);
    let editor_on_map = Rc::downgrade(&editor);
    content.connect_map(move |_| {
        if let Some(editor) = editor_on_map.upgrade() {
            editor.start_refresh();
        }
    });

    let state = Rc::downgrade(&editor);
    window.connect_close_request(move |_| {
        if state.upgrade().is_some_and(|editor| editor.busy.get()) {
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    stack.connect_visible_child_name_notify(move |stack| {
        if stack.visible_child_name().as_deref() == Some("displays") {
            editor.start_refresh();
        }
    });
}

fn watch_hotplug(widget: &impl IsA<gtk::Widget>, editor: &Rc<Editor>) {
    let widget = widget.as_ref().downgrade();
    let editor = Rc::downgrade(editor);
    let Some(model) = gdk_monitors() else {
        return;
    };
    model.connect_items_changed(move |_, _, _, _| {
        let editor = editor.clone();
        let widget = widget.clone();
        glib::timeout_add_local_once(Duration::from_millis(180), move || {
            if widget.upgrade().is_some_and(|widget| widget.is_mapped())
                && let Some(editor) = editor.upgrade()
            {
                editor.start_refresh();
            }
        });
    });
}

fn gdk_monitors() -> Option<gio::ListModel> {
    gtk::gdk::Display::default().map(|display| display.monitors())
}

fn editor(content: &gtk::Box, host: Host) -> Rc<Editor> {
    let compact = host.compact();
    let page = Rc::new(Editor {
        host,
        outputs: RefCell::new(Vec::new()),
        busy: Cell::new(false),
        updating: Cell::new(false),
        selector: gtk::DropDown::from_strings(&[]),
        enabled: gtk::Switch::new(),
        scale: gtk::SpinButton::with_range(50.0, 400.0, 5.0),
        placement: gtk::DropDown::from_strings(&PLACEMENTS.map(|(key, _)| tr(key))),
        reference: gtk::DropDown::from_strings(&[]),
        form: gtk::Box::new(gtk::Orientation::Vertical, 12),
        status: gtk::Label::new(None),
        details: gtk::Label::new(None),
        refresh: gtk::Button::with_label(tr(if compact {
            "refresh"
        } else {
            "display-refresh"
        })),
        apply: gtk::Button::with_label(tr(if compact { "apply" } else { "display-apply" })),
    });
    page.scale.set_digits(1);
    page.scale.set_numeric(true);
    page.scale
        .set_update_policy(gtk::SpinButtonUpdatePolicy::IfValid);
    page.status.set_wrap(true);
    page.status.set_xalign(0.0);
    page.details.set_xalign(0.0);
    page.details.add_css_class("dim-label");
    if compact {
        page.status.set_max_width_chars(32);
        page.details.set_max_width_chars(32);
        page.details.set_wrap(true);
    }
    page.apply.add_css_class("suggested-action");
    page.form.append(&page.details);
    page.form.append(&row("display-enabled", &page.enabled));
    page.form.append(&row("display-scale", &page.scale));
    page.form.append(&row("display-position", &page.placement));
    page.form
        .append(&row("display-relative-to", &page.reference));
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    actions.set_halign(gtk::Align::End);
    actions.append(&page.refresh);
    actions.append(&page.apply);
    content.append(&page.selector);
    content.append(&page.form);
    content.append(&actions);
    content.append(&page.status);
    page.select_output();

    let state = Rc::downgrade(&page);
    page.selector.connect_selected_notify(move |_| {
        if let Some(page) = state.upgrade() {
            page.select_output();
        }
    });
    let state = Rc::downgrade(&page);
    page.enabled.connect_active_notify(move |_| {
        if let Some(page) = state.upgrade() {
            page.update_controls();
        }
    });
    let state = Rc::downgrade(&page);
    page.placement.connect_selected_notify(move |_| {
        if let Some(page) = state.upgrade() {
            page.update_controls();
        }
    });

    let state = Rc::downgrade(&page);
    page.refresh.connect_clicked(move |_| {
        if let Some(page) = state.upgrade() {
            page.start_refresh();
        }
    });
    let state = Rc::downgrade(&page);
    page.apply.connect_clicked(move |_| {
        let Some(page) = state.upgrade() else {
            return;
        };
        let selected = page.selector.selected() as usize;
        if page.busy.get() || selected >= page.outputs.borrow().len() {
            return;
        }
        page.scale.update();
        let (enabled, percent, placement, reference) = (
            page.enabled.is_active(),
            page.scale.value(),
            page.placement.selected() as usize,
            page.reference.selected() as usize,
        );
        let editor = page.clone();
        page.run(async move {
            editor
                .apply(selected, enabled, percent, placement, reference)
                .await
        });
    });
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn displays() -> Vec<Output> {
        serde_json::from_str(r#"[
            {"name":"eDP-1","description":"Built-in","enabled":true,
             "scale":1.0,"position":{"x":0,"y":0},"transform":"normal","adaptive_sync":null,
             "modes":[{"width":1366,"height":768,"refresh":59.997,"current":true,"preferred":true}]},
            {"name":"HDMI-A-1","description":null,"enabled":true,
             "scale":1.5,"position":{"x":1366,"y":0},"transform":"normal","adaptive_sync":false,
             "modes":[{"width":1920,"height":1080,"refresh":60.0,"current":true,"preferred":true}]},
            {"name":"DP-1","description":"Spare","enabled":false,
             "modes":[{"width":1920,"height":1080,"refresh":60.0,"current":false,"preferred":true}]}
        ]"#).unwrap()
    }

    #[test]
    fn scales_only_the_selected_output() {
        let change = plan(&displays(), 1, true, 125.0, 0, None).unwrap().unwrap();
        assert_eq!(change.apply, ["--output", "HDMI-A-1", "--scale", "1.25"]);
        assert_eq!(change.restore, ["--output", "HDMI-A-1", "--scale", "1.5"]);
        assert!(
            plan(&displays(), 1, true, 150.0, 0, None)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn enables_a_disabled_output_and_restores_its_disabled_state() {
        let change = plan(&displays(), 2, true, 150.0, 0, Some("eDP-1"))
            .unwrap()
            .unwrap();
        assert_eq!(
            change.apply,
            [
                "--output",
                "DP-1",
                "--on",
                "--scale",
                "1.5",
                "--right-of",
                "eDP-1"
            ]
        );
        assert_eq!(change.restore, ["--output", "DP-1", "--off"]);
    }

    #[test]
    fn restores_the_original_position_after_moving_an_output() {
        let change = plan(&displays(), 1, true, 150.0, 2, Some("eDP-1"))
            .unwrap()
            .unwrap();
        assert_eq!(change.apply, ["--output", "HDMI-A-1", "--left-of", "eDP-1"]);
        assert_eq!(
            change.restore,
            ["--output", "HDMI-A-1", "--pos", "1366,0", "--scale", "1.5"]
        );
    }

    #[test]
    fn protects_the_last_output_and_restores_the_previous_mode() {
        let mut outputs = displays();
        let change = plan(&outputs, 0, false, 100.0, 0, None).unwrap().unwrap();
        assert_eq!(change.apply, ["--output", "eDP-1", "--off"]);
        assert_eq!(
            change.restore,
            [
                "--output",
                "eDP-1",
                "--pos",
                "0,0",
                "--scale",
                "1",
                "--on",
                "--mode",
                "1366x768@59.997Hz",
                "--transform",
                "normal",
            ]
        );
        outputs[1].enabled = false;
        assert!(matches!(
            plan(&outputs, 0, false, 100.0, 0, None),
            Err("display-last-active")
        ));
    }
}
