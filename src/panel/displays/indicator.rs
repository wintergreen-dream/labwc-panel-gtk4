use super::{Host, editor, profiles, tr, watch_hotplug};
use crate::panel::{keyboard_popover_toggle, modules, popover, suppress_tooltip};
use gtk::prelude::*;

pub fn button(window: &gtk::Window, height: i32) -> gtk::Button {
    let title = tr("displays");
    let (button, _) = modules::button(height, "displays", "video-display-symbolic", title);
    button.update_property(&[gtk::accessible::Property::Label(title)]);
    let popup = popover(&button);
    popup.set_widget_name("labwc-displays");
    suppress_tooltip(&button, &popup);

    let menu = popup.downgrade();
    let toggle = keyboard_popover_toggle(window, &popup);
    button.connect_clicked(move |_| {
        if let Some(popup) = menu.upgrade()
            && popup.child().is_none()
        {
            let body = modules::popup_body(&popup);
            body.append(&modules::popup_heading(title));
            let profile_section = gtk::Box::new(gtk::Orientation::Vertical, 6);
            body.append(&profile_section);
            let editor = editor(&body, Host::Indicator(menu.clone()));
            watch_hotplug(&body, &editor);
            let profiles = profiles::attach(&profile_section, &editor);
            popup.connect_show(move |_| {
                profiles.reload();
                editor.start_refresh();
            });
        }
        toggle();
    });
    button
}
