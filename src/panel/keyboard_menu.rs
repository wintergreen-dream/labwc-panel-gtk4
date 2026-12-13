use crate::panel::i18n::{message as tr_format, text as tr};
use gtk::{gio, glib, prelude::*};
use std::{cell::RefCell, rc::Rc};

use super::{
    config::{Config, SWITCH_COMMAND},
    windows::Windows,
};

pub fn attach(
    win: &gtk::Window,
    button: &gtk::Button,
    windows: Option<&Rc<RefCell<Windows>>>,
    config: Rc<Config>,
) {
    let popup = super::popover(button);
    super::suppress_tooltip(button, &popup);
    let items = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let heading = gtk::Label::new(Some(tr("keyboard-layout")));
    heading.add_css_class("labwc-popup-heading");
    heading.set_xalign(0.0);
    let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
    body.append(&heading);
    body.append(&items);
    popup.set_child(Some(&body));
    let windows = windows.map(Rc::downgrade);
    let weak = button.downgrade();
    popup.connect_show(move |popup| {
        let command: Rc<str> = Rc::from(config.get("keyboard", "switch-command", SWITCH_COMMAND));
        while let Some(child) = items.first_child() {
            items.remove(&child);
        }
        let state = windows.as_ref().and_then(|state| state.upgrade());
        let state = state.as_ref().map(|windows| windows.borrow());
        let (names, current) = state
            .as_ref()
            .map_or((&[][..], None), |state| state.layouts());
        if names.is_empty() {
            items.append(&gtk::Label::new(Some(tr(
                "keyboard-layouts-are-not-available-yet",
            ))));
            return;
        }
        for (index, name) in names.iter().enumerate() {
            let label = if Some(index) == current {
                format!("✓  {name}")
            } else {
                name.clone()
            };
            let choice = gtk::Button::with_label(&label);
            choice.add_css_class("flat");
            choice.set_sensitive(
                Some(index) == current || (!command.is_empty() && current.is_some()),
            );
            let steps = current.map_or(0, |group| (index + names.len() - group) % names.len());
            connect(&choice, popup, weak.clone(), command.clone(), steps);
            items.append(&choice);
        }
        if current.is_none() && !command.is_empty() {
            let next = gtk::Button::with_label(tr("next-keyboard-layout"));
            next.add_css_class("flat");
            connect(&next, popup, weak.clone(), command.clone(), 1);
            items.append(&next);
        }
    });
    let toggle = super::keyboard_popover_toggle(win, &popup);
    button.connect_clicked(move |_| toggle());
}

fn connect(
    choice: &gtk::Button,
    popup: &gtk::Popover,
    button: glib::WeakRef<gtk::Button>,
    command: Rc<str>,
    steps: usize,
) {
    let popup = popup.downgrade();
    choice.connect_clicked(move |_| {
        if let Some(popup) = popup.upgrade() {
            let tray = super::tray::enclosing_popup(&popup);
            popup.popdown();
            if steps != 0
                && let Some(tray) = tray
            {
                tray.popdown();
            }
        }
        if steps == 0 {
            return;
        }
        // Restore the application's keyboard focus before invoking its configured layout shortcut.
        let command = command.clone();
        let button = button.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(70), move || {
            let count = steps.to_string();
            let args = [
                "sh",
                "-c",
                "i=0; while [ \"$i\" -lt \"$1\" ]; do sh -c \"$2\" || exit; i=$((i+1)); done",
                "labwc-panel-layout",
                &count,
                &command,
            ]
            .map(std::ffi::OsStr::new);
            let report = move |error: String| {
                eprintln!(
                    "{}",
                    tr_format("keyboard-layout-2", &[("error", format!("{}", error))])
                );
                if let Some(button) = button.upgrade() {
                    button.set_tooltip_text(Some(tr(
                        "could-not-switch-the-keyboard-layout-check-switch-command",
                    )));
                }
            };
            match gio::Subprocess::newv(&args, gio::SubprocessFlags::NONE) {
                Ok(child) => child.wait_check_async(gio::Cancellable::NONE, move |result| {
                    if let Err(error) = result {
                        report(error.to_string());
                    }
                }),
                Err(error) => report(error.to_string()),
            }
        });
    });
}
