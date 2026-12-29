use super::{
    apps,
    config::{self, Config},
};
use crate::panel::i18n::{message as tr_format, text as tr};
use gtk::{gdk, gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::{Rc, Weak},
};

struct Entry {
    id: String,
    row: gtk::ListBoxRow,
    on_panel: Option<gtk::CheckButton>,
}

struct Removed {
    editor: Weak<ListEditor>,
    index: usize,
    entry: Entry,
}

struct Undo {
    button: gtk::Button,
    status: gtk::Label,
    removed: RefCell<Option<Removed>>,
}

impl Undo {
    fn new(status: &gtk::Label) -> Rc<Self> {
        let button = gtk::Button::with_label(tr("restore"));
        button.add_css_class("flat");
        button.set_visible(false);
        let undo = Rc::new(Self {
            button,
            status: status.clone(),
            removed: RefCell::new(None),
        });
        let weak = Rc::downgrade(&undo);
        undo.button.connect_clicked(move |_| {
            if let Some(undo) = weak.upgrade()
                && let Some(removed) = undo.removed.take()
            {
                undo.button.set_visible(false);
                if let Some(editor) = removed.editor.upgrade()
                    && editor.can_add(&removed.entry.id)
                {
                    let row = removed.entry.row.clone();
                    editor.insert(removed.index, removed.entry);
                    if editor.list.is_mapped() {
                        row.grab_focus();
                    }
                }
                undo.status.set_text("");
            }
        });
        undo
    }

    fn clear(&self) {
        self.removed.take();
        self.button.set_visible(false);
    }
}

struct ListEditor {
    list: gtk::ListBox,
    move_buttons: [gtk::Button; 2],
    rows: RefCell<Vec<Entry>>,
    undo: Rc<Undo>,
    config: Option<Rc<Config>>,
    marker: RefCell<Option<(gtk::ListBoxRow, bool)>>,
    hover_y: Cell<Option<f64>>,
    scrolling: Cell<bool>,
}

impl ListEditor {
    fn new(undo: Rc<Undo>, config: Option<Rc<Config>>) -> Rc<Self> {
        let editor = Rc::new(Self {
            list: gtk::ListBox::new(),
            move_buttons: ["go-up-symbolic", "go-down-symbolic"].map(gtk::Button::from_icon_name),
            rows: RefCell::new(Vec::new()),
            undo,
            config,
            marker: RefCell::new(None),
            hover_y: Cell::new(None),
            scrolling: Cell::new(false),
        });
        let weak = Rc::downgrade(&editor);
        editor.list.set_sort_func(move |left, right| {
            let Some(editor) = weak.upgrade() else {
                return gtk::Ordering::Equal;
            };
            let rows = editor.rows.borrow();
            let position =
                |target: &gtk::ListBoxRow| rows.iter().position(|entry| &entry.row == target);
            position(left).cmp(&position(right)).into()
        });
        let weak = Rc::downgrade(&editor);
        editor.list.connect_selected_rows_changed(move |_| {
            if let Some(editor) = weak.upgrade() {
                editor.refresh_move_buttons();
            }
        });
        editor.refresh_move_buttons();
        editor
    }

    fn refresh_move_buttons(&self) {
        for (button, delta) in self.move_buttons.iter().zip([-1, 1]) {
            let enabled = self
                .list
                .selected_row()
                .is_some_and(|row| self.list.row_at_index(row.index() + delta).is_some());
            button.set_sensitive(enabled);
        }
    }

    fn entry(self: &Rc<Self>, id: String, caption: &str) -> Entry {
        let row = gtk::ListBoxRow::new();
        row.add_css_class("settings-list-row");
        row.set_activatable(false);
        let label = gtk::Label::new(Some(caption));
        label.set_xalign(0.0);
        label.set_hexpand(true);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let handle = gtk::Image::from_icon_name("list-drag-handle-symbolic");
        handle.set_cursor_from_name(Some("grab"));
        handle.set_tooltip_text(Some(tr("drag-row")));
        handle.set_margin_start(4);
        handle.set_margin_end(4);
        line.append(&handle);
        line.append(&label);
        let on_panel = self
            .config
            .as_ref()
            .filter(|_| config::is_indicator(&id))
            .map(|config| {
                let toggle = gtk::CheckButton::with_label(tr("on-panel"));
                toggle.set_active(!config.tray_items().contains(&id));
                toggle.set_tooltip_text(Some(tr("uncheck-to-move-the-indicator-to-the-tray")));
                let accessible = tr_format("show-on-panel", &[("caption", format!("{}", caption))]);
                toggle.update_property(&[gtk::accessible::Property::Label(&accessible)]);
                line.append(&toggle);
                toggle
            });
        let remove = gtk::Button::from_icon_name("window-close-symbolic");
        remove.add_css_class("flat");
        remove.add_css_class("settings-remove");
        let action = tr_format("remove", &[("caption", format!("{}", caption))]);
        remove.set_tooltip_text(Some(&action));
        remove.update_property(&[gtk::accessible::Property::Label(&action)]);
        let editor = Rc::downgrade(self);
        let target = row.downgrade();
        remove.connect_clicked(move |_| {
            if let (Some(editor), Some(row)) = (editor.upgrade(), target.upgrade()) {
                editor.remove(&row);
            }
        });
        if id != "tray" {
            line.append(&remove);
        }

        let drag = gtk::DragSource::builder()
            .actions(gdk::DragAction::MOVE)
            .build();
        let weak = row.downgrade();
        drag.connect_prepare(move |_, _, _| {
            let row = weak.upgrade()?;
            Some(gdk::ContentProvider::for_value(&row.to_value()))
        });
        let weak = row.downgrade();
        drag.connect_drag_begin(move |source, _| {
            let Some(row) = weak.upgrade() else { return };
            let preview = gtk::WidgetPaintable::new(Some(&row));
            source.set_icon(Some(&preview), 12, row.height() / 2);
        });
        handle.add_controller(drag);
        row.set_child(Some(&line));
        Entry { id, row, on_panel }
    }

    fn append(self: &Rc<Self>, value: String, caption: &str) {
        let entry = self.entry(value, caption);
        let row = entry.row.clone();
        self.rows.borrow_mut().push(entry);
        self.list.append(&row);
    }

    fn insert(&self, index: usize, entry: Entry) {
        let row = entry.row.clone();
        let mut rows = self.rows.borrow_mut();
        let index = index.min(rows.len());
        rows.insert(index, entry);
        drop(rows);
        self.list.append(&row);
        self.list.select_row(Some(&row));
        self.refresh_move_buttons();
    }

    fn remove(self: &Rc<Self>, row: &gtk::ListBoxRow) {
        let index = row.index() as usize;
        let entry = self.rows.borrow_mut().remove(index);
        self.list.remove(row);
        if let Some(next) = self
            .list
            .row_at_index(index as i32)
            .or_else(|| self.list.last_child().and_downcast::<gtk::ListBoxRow>())
        {
            self.list.select_row(Some(&next));
            next.grab_focus();
        }
        self.undo.removed.replace(Some(Removed {
            editor: Rc::downgrade(self),
            index,
            entry,
        }));
        self.undo.status.remove_css_class("error");
        self.undo.status.set_text(tr("row-removed"));
        self.undo.button.set_visible(true);
        self.refresh_move_buttons();
    }

    fn move_row(&self, row: &gtk::ListBoxRow, next: usize) {
        let index = row.index() as usize;
        if index == next {
            return;
        }
        let mut rows = self.rows.borrow_mut();
        let item = rows.remove(index);
        rows.insert(next, item);
        drop(rows);
        // Sort in place so GTK keeps the same selected row across consecutive moves.
        self.list.invalidate_sort();
        self.list.select_row(Some(row));
        self.refresh_move_buttons();
    }

    fn insertion(&self, row: &gtk::ListBoxRow, y: f64) -> Option<(gtk::ListBoxRow, bool, usize)> {
        if row.parent().as_ref() != Some(self.list.upcast_ref()) {
            return None;
        }
        let target = self
            .list
            .row_at_y(y.floor() as i32)
            .or_else(|| self.list.last_child()?.downcast().ok())?;
        let bounds = target.allocation();
        let after = y >= f64::from(bounds.y()) + f64::from(bounds.height()) / 2.0;
        let slot = target.index() + i32::from(after);
        let next = slot - i32::from(row.index() < slot);
        (next != row.index()).then_some((target, after, next as usize))
    }

    fn mark(&self, slot: Option<(gtk::ListBoxRow, bool, usize)>) {
        let next = slot.map(|(row, after, _)| (row, after));
        let mut marker = self.marker.borrow_mut();
        if *marker == next {
            return;
        }
        if let Some((row, after)) = marker.take() {
            row.remove_css_class(if after { "drop-after" } else { "drop-before" });
        }
        if let Some((row, after)) = &next {
            row.add_css_class(if *after { "drop-after" } else { "drop-before" });
        }
        *marker = next;
    }

    fn enable_drag(self: &Rc<Self>, scroll: &gtk::ScrolledWindow) {
        let target = gtk::DropTarget::new(gtk::ListBoxRow::static_type(), gdk::DragAction::MOVE);
        target.set_preload(true);
        let weak = Rc::downgrade(self);
        let adjustment = scroll.vadjustment();
        let motion = move |target: &gtk::DropTarget, _: f64, y: f64| {
            let Some(editor) = weak.upgrade() else {
                return gdk::DragAction::empty();
            };
            editor.hover_y.set(Some(y - adjustment.value()));
            let source = target.value_as::<gtk::ListBoxRow>();
            editor.mark(source.as_ref().and_then(|row| editor.insertion(row, y)));
            if source.is_some_and(|row| row.parent().as_ref() != Some(editor.list.upcast_ref())) {
                gdk::DragAction::empty()
            } else {
                gdk::DragAction::MOVE
            }
        };
        target.connect_motion(motion.clone());
        let weak = Rc::downgrade(self);
        let scroller = scroll.downgrade();
        target.connect_enter(move |target, x, y| {
            let action = motion(target, x, y);
            if let (Some(scroll), Some(editor)) = (scroller.upgrade(), weak.upgrade())
                && !editor.scrolling.replace(true)
            {
                let weak = weak.clone();
                let target = target.downgrade();
                scroll.add_tick_callback(move |scroll, _| {
                    let (Some(editor), Some(target)) = (weak.upgrade(), target.upgrade()) else {
                        return glib::ControlFlow::Break;
                    };
                    let Some(y) = editor.hover_y.get() else {
                        editor.scrolling.set(false);
                        return glib::ControlFlow::Break;
                    };
                    let adjustment = scroll.vadjustment();
                    let edge = 25.0;
                    let delta = if y < edge {
                        -4.0
                    } else if y > adjustment.page_size() - edge {
                        4.0
                    } else {
                        0.0
                    };
                    if delta != 0.0
                        && let Some(row) = target.value_as::<gtk::ListBoxRow>()
                        && row.parent().as_ref() == Some(editor.list.upcast_ref())
                    {
                        let previous = adjustment.value();
                        adjustment.set_value(previous + delta);
                        if adjustment.value() != previous {
                            editor.mark(editor.insertion(&row, y + adjustment.value()));
                        }
                    }
                    glib::ControlFlow::Continue
                });
            }
            action
        });
        let weak = Rc::downgrade(self);
        target.connect_leave(move |_| {
            if let Some(editor) = weak.upgrade() {
                editor.hover_y.set(None);
                editor.mark(None);
            }
        });
        let weak = Rc::downgrade(self);
        target.connect_drop(move |_, value, _, y| {
            let Some(editor) = weak.upgrade() else {
                return false;
            };
            editor.hover_y.set(None);
            editor.mark(None);
            if let Ok(row) = value.get::<gtk::ListBoxRow>()
                && let Some((_, _, next)) = editor.insertion(&row, y)
            {
                editor.move_row(&row, next);
                true
            } else {
                false
            }
        });
        self.list.add_controller(target);
    }

    fn attach(self: &Rc<Self>, box_: &gtk::Box, add: &gtk::MenuButton) {
        let scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_height(140)
            .child(&self.list)
            .build();
        self.enable_drag(&scroll);

        let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        toolbar.append(add);
        let arrows = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        arrows.add_css_class("linked");
        arrows.set_halign(gtk::Align::End);
        arrows.set_hexpand(true);
        for (button, (delta, caption)) in self
            .move_buttons
            .iter()
            .zip([(-1, tr("move-up")), (1, tr("move-down"))])
        {
            button.set_tooltip_text(Some(caption));
            button.update_property(&[gtk::accessible::Property::Label(caption)]);
            let editor = Rc::downgrade(self);
            let adjustment = scroll.vadjustment();
            button.connect_clicked(move |_| {
                if let Some(editor) = editor.upgrade() {
                    editor.move_selected(delta, &adjustment);
                }
            });
            arrows.append(button);
        }
        toolbar.append(&arrows);
        box_.append(&toolbar);
        box_.append(&scroll);

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let editor = Rc::downgrade(self);
        let adjustment = scroll.vadjustment();
        keys.connect_key_pressed(move |_, key, _, state| {
            let delta = match key {
                gdk::Key::Up => -1,
                gdk::Key::Down => 1,
                _ => return glib::Propagation::Proceed,
            };
            if state & gtk::accelerator_get_default_mod_mask() != gdk::ModifierType::ALT_MASK {
                return glib::Propagation::Proceed;
            }
            if let Some(editor) = editor.upgrade() {
                editor.move_selected(delta, &adjustment);
            }
            glib::Propagation::Stop
        });
        self.list.add_controller(keys);
    }

    fn move_selected(&self, delta: i32, adjustment: &gtk::Adjustment) {
        let Some(row) = self.list.selected_row() else {
            return;
        };
        let next = row.index() + delta;
        if self.list.row_at_index(next).is_none() {
            return;
        }
        self.move_row(&row, next as usize);
        let row = row.downgrade();
        let adjustment = adjustment.clone();
        self.list.add_tick_callback(move |_, _| {
            let row = row.clone();
            let adjustment = adjustment.clone();
            glib::idle_add_local_once(move || {
                if let Some(row) = row.upgrade()
                    && row.is_selected()
                {
                    let bounds = row.allocation();
                    adjustment.clamp_page(
                        f64::from(bounds.y()),
                        f64::from(bounds.y() + bounds.height()),
                    );
                }
            });
            glib::ControlFlow::Break
        });
    }

    fn can_add(&self, id: &str) -> bool {
        self.config.is_none()
            || id.starts_with("spacer:")
            || id == "stretch"
            || !self.rows.borrow().iter().any(|entry| entry.id == id)
    }

    fn add_button(self: &Rc<Self>, available: Vec<(String, String)>) -> gtk::MenuButton {
        let button = gtk::MenuButton::builder().label(tr("add")).build();
        let popup = gtk::Popover::new();
        popup.set_position(gtk::PositionType::Top);
        button.set_popover(Some(&popup));
        let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let search = gtk::SearchEntry::builder()
            .placeholder_text(tr("search"))
            .build();
        body.append(&search);
        let choices = gtk::ListBox::new();
        choices.set_activate_on_single_click(true);
        let empty = gtk::Label::new(Some(tr("no-matches")));
        empty.add_css_class("dim-label");
        choices.set_placeholder(Some(&empty));
        let scroll = gtk::ScrolledWindow::builder()
            .min_content_width(280)
            .min_content_height(160)
            .max_content_height(260)
            .propagate_natural_height(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&choices)
            .build();
        body.append(&scroll);
        popup.set_child(Some(&body));

        let available = Rc::new(available);
        let shown = Rc::new(RefCell::new(Vec::new()));
        let editor = Rc::downgrade(self);
        let render = {
            let (available, shown, choices) = (available.clone(), shown.clone(), choices.clone());
            move |query: &str| {
                let Some(editor) = editor.upgrade() else {
                    return;
                };
                while let Some(row) = choices.row_at_index(0) {
                    choices.remove(&row);
                }
                let query = query.trim().to_lowercase();
                let mut shown = shown.borrow_mut();
                shown.clear();
                for (index, (id, caption)) in available.iter().enumerate() {
                    if !editor.can_add(id)
                        || (!caption.to_lowercase().contains(&query)
                            && !id.to_lowercase().contains(&query))
                    {
                        continue;
                    }
                    shown.push(index);
                    let label = gtk::Label::new(Some(caption));
                    label.set_xalign(0.0);
                    label.set_margin_start(6);
                    label.set_margin_end(6);
                    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
                    choices.append(&label);
                }
                choices.select_row(choices.row_at_index(0).as_ref());
            }
        };
        search.connect_changed({
            let render = render.clone();
            move |search| render(&search.text())
        });
        popup.connect_show({
            let search = search.clone();
            move |_| {
                if search.text().is_empty() {
                    render("");
                } else {
                    search.set_text("");
                }
                search.grab_focus();
            }
        });

        let editor = Rc::downgrade(self);
        let popup = popup.downgrade();
        let choose = move |row: &gtk::ListBoxRow| {
            let (Some(editor), Some(popup)) = (editor.upgrade(), popup.upgrade()) else {
                return;
            };
            let Some(index) = shown.borrow().get(row.index() as usize).copied() else {
                return;
            };
            let (id, caption) = &available[index];
            if editor.can_add(id) {
                let index = editor.list.selected_row().map_or_else(
                    || editor.rows.borrow().len(),
                    |row| row.index() as usize + 1,
                );
                let entry = editor.entry(id.clone(), caption);
                let row = entry.row.clone();
                popup.popdown();
                editor.insert(index, entry);
                row.grab_focus();
            }
        };
        choices.connect_row_activated({
            let choose = choose.clone();
            move |_, row| choose(row)
        });
        let keys = gtk::EventControllerKey::new();
        let list = choices.downgrade();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Down
                && let Some(row) = list.upgrade().and_then(|list| list.selected_row())
            {
                row.grab_focus();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        search.add_controller(keys);
        search.connect_activate(move |_| {
            if let Some(row) = choices.selected_row() {
                choose(&row);
            }
        });
        button
    }

    fn values(&self) -> String {
        self.rows
            .borrow()
            .iter()
            .map(|entry| entry.id.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

struct CustomPlaces {
    entries: RefCell<Vec<config::CustomPlace>>,
    list: gtk::Box,
    window: glib::WeakRef<gtk::Window>,
}

impl CustomPlaces {
    fn attach(grid: &gtk::Grid, row: i32, window: &gtk::Window, config: &Config) -> Rc<Self> {
        let list = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let mut entries = config.custom_places();
        let order = config.menu_places(&entries);
        entries.sort_by_key(|place| {
            order
                .iter()
                .position(|id| id == &place.id)
                .unwrap_or(usize::MAX)
        });
        let draft = Rc::new(Self {
            entries: RefCell::new(entries),
            list,
            window: window.downgrade(),
        });
        let section = gtk::Box::new(gtk::Orientation::Vertical, 6);
        section.append(&section_heading(tr("custom-folders")));
        section.append(&draft.list);
        let add = gtk::Button::with_label(tr("add-folder"));
        add.set_halign(gtk::Align::Start);
        let weak = Rc::downgrade(&draft);
        add.connect_clicked(move |_| {
            if let Some(draft) = weak.upgrade() {
                draft.edit(None);
            }
        });
        section.append(&add);
        grid.attach(&section, 0, row, 2, 1);
        draft.render();
        draft
    }

    fn render(self: &Rc<Self>) {
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        for (index, place) in self.entries.borrow().iter().enumerate() {
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            let label = gtk::Label::new(Some(&place.name));
            label.set_xalign(0.0);
            label.set_hexpand(true);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            label.set_tooltip_text(Some(&place.path.to_string_lossy()));
            line.append(&label);
            for (icon, caption, remove) in [
                ("document-edit-symbolic", tr("edit-folder"), false),
                ("user-trash-symbolic", tr("remove-from-menu"), true),
            ] {
                let button = gtk::Button::from_icon_name(icon);
                button.set_tooltip_text(Some(caption));
                button.update_property(&[gtk::accessible::Property::Label(caption)]);
                button.add_css_class("flat");
                let weak = Rc::downgrade(self);
                button.connect_clicked(move |_| {
                    if let Some(draft) = weak.upgrade() {
                        if remove {
                            draft.entries.borrow_mut().remove(index);
                            draft.render();
                        } else {
                            draft.edit(Some(index));
                        }
                    }
                });
                line.append(&button);
            }
            self.list.append(&line);
        }
        self.list.set_visible(!self.entries.borrow().is_empty());
    }

    fn edit(self: &Rc<Self>, index: Option<usize>) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let dialog = gtk::Window::builder()
            .title(if index.is_some() {
                tr("edit-folder")
            } else {
                tr("add-folder-2")
            })
            .transient_for(&window)
            .modal(true)
            .destroy_with_parent(true)
            .default_width(620)
            .build();
        dialog.add_css_class("labwc-surface");
        let cancel = gtk::Button::with_label(tr("cancel"));
        let save = gtk::Button::with_label(tr("done"));
        save.add_css_class("suggested-action");
        dialog.set_default_widget(Some(&save));
        let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
        body.set_margin_start(12);
        body.set_margin_end(12);
        body.set_margin_top(12);
        body.set_margin_bottom(12);
        let form = form_grid();
        let path = gtk::Entry::new();
        path.set_placeholder_text(Some(tr("path-to-folder")));
        let name = gtk::Entry::new();
        name.set_placeholder_text(Some(tr("defaults-to-folder-name")));
        let icon = gtk::Entry::new();
        icon.set_placeholder_text(Some(tr("icon-name-or-file-path")));
        for (row, label, field, folder) in [
            (0, tr("folder"), &path, Some(true)),
            (1, tr("name"), &name, None),
            (2, tr("icon"), &icon, Some(false)),
        ] {
            field.set_activates_default(true);
            if let Some(folder) = folder {
                let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                field.set_hexpand(true);
                field.update_property(&[gtk::accessible::Property::Label(label)]);
                line.append(field);
                line.append(&Self::pick_button(&dialog, field, folder));
                MenuFields::attach(&form, row, label, &line);
            } else {
                MenuFields::attach(&form, row, label, field);
            }
        }
        let error = gtk::Label::new(None);
        error.set_xalign(0.0);
        error.set_wrap(true);
        error.add_css_class("error");
        form.attach(&error, 0, 3, 2, 1);
        body.append(&form);
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        actions.set_halign(gtk::Align::End);
        actions.append(&cancel);
        actions.append(&save);
        body.append(&actions);
        dialog.set_child(Some(&body));
        let close = dialog.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(dialog) = close.upgrade() {
                dialog.close();
            }
        });
        let keys = gtk::EventControllerKey::new();
        let close = dialog.downgrade();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                if let Some(dialog) = close.upgrade() {
                    dialog.close();
                }
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        dialog.add_controller(keys);
        if let Some(place) = index.and_then(|index| self.entries.borrow().get(index).cloned()) {
            path.set_text(&place.path.to_string_lossy());
            name.set_text(&place.name);
            icon.set_text(&place.icon);
        }
        let draft = self.clone();
        let close = dialog.downgrade();
        save.connect_clicked(move |_| {
            let path = path.text();
            let path = path.trim();
            let location = path.strip_prefix("~/").map_or_else(
                || PathBuf::from(path),
                |relative| glib::home_dir().join(relative),
            );
            if !location.is_absolute() {
                error.set_text(tr("specify-an-absolute-path-or-one-starting-with"));
                return;
            }
            let mut place = config::CustomPlace::new(location, &name.text(), &icon.text());
            let mut entries = draft.entries.borrow_mut();
            if let Some(index) = index {
                place.id.clone_from(&entries[index].id);
                entries[index] = place;
            } else {
                entries.push(place);
            }
            drop(entries);
            draft.render();
            if let Some(dialog) = close.upgrade() {
                dialog.close();
            }
        });
        dialog.present();
    }

    fn pick_button(dialog: &gtk::Window, entry: &gtk::Entry, folder: bool) -> gtk::Button {
        let button = gtk::Button::with_label(tr("choose"));
        let parent = dialog.downgrade();
        let field = entry.downgrade();
        button.connect_clicked(move |_| {
            let Some(parent) = parent.upgrade() else {
                return;
            };
            let picker = gtk::FileDialog::builder()
                .title(if folder {
                    tr("choose-folder")
                } else {
                    tr("choose-icon-file")
                })
                .build();
            let field = field.clone();
            let picked = move |result: Result<gio::File, glib::Error>| {
                if let (Some(field), Some(path)) =
                    (field.upgrade(), result.ok().and_then(|file| file.path()))
                {
                    field.set_text(&path.to_string_lossy());
                }
            };
            if folder {
                picker.select_folder(Some(&parent), gio::Cancellable::NONE, picked);
            } else {
                picker.open(Some(&parent), gio::Cancellable::NONE, picked);
            }
        });
        button
    }
}

struct MenuFields {
    sizes: Vec<(config::MenuNumber, gtk::SpinButton)>,
    category_icons: gtk::DropDown,
    mode: gtk::DropDown,
    text: gtk::Entry,
    icon: gtk::Entry,
    places: Vec<(&'static str, gtk::CheckButton)>,
    custom_places: Rc<CustomPlaces>,
    actions: Vec<(&'static str, gtk::CheckButton)>,
}

impl MenuFields {
    fn add_page(stack: &gtk::Stack, window: &gtk::Window, config: &Config) -> Self {
        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        let menu_sections = gtk::Stack::new();
        let switcher = gtk::StackSwitcher::builder()
            .stack(&menu_sections)
            .halign(gtk::Align::Start)
            .build();
        content.append(&switcher);
        let grid = form_grid();
        let button_grid = form_grid();
        let right_grid = form_grid();
        for (id, label, form) in [
            ("sizes", tr("sizes-and-icons"), &grid),
            ("button", tr("menu-button"), &button_grid),
            ("right", tr("right-column"), &right_grid),
        ] {
            menu_sections.add_titled(&scroll_page(form), Some(id), label);
        }
        content.append(&menu_sections);
        stack.add_titled(&content, Some("menu"), tr("application-menu"));
        let sizes = [
            config::MENU_WIDTH,
            config::MENU_HEIGHT,
            config::PINNED_ICON_SIZE,
            config::APP_ICON_SIZE,
            config::SHORTCUT_ICON_SIZE,
            config::ACTION_ICON_SIZE,
            config::MENU_BUTTON_ICON_SIZE,
        ]
        .into_iter()
        .enumerate()
        .map(|(row, spec)| {
            let spin = gtk::SpinButton::with_range(spec.min.into(), spec.max.into(), 1.0);
            spin.set_numeric(true);
            spin.set_value(config.menu_number(spec).into());
            if spec.key == config::MENU_BUTTON_ICON_SIZE.key {
                Self::attach(&button_grid, 4, tr(spec.label), &spin);
            } else {
                Self::attach(&grid, row as i32, tr(spec.label), &spin);
            }
            (spec, spin)
        })
        .collect::<Vec<_>>();

        let category_icons = gtk::DropDown::from_strings(&[
            tr("menu-category-symbolic"),
            tr("menu-category-full-color"),
        ]);
        category_icons.set_selected(u32::from(config.colorful_category_icons()));
        Self::attach(&grid, 7, tr("menu-category-icons"), &category_icons);

        let modes = config::MENU_MODES
            .iter()
            .map(|(_, label)| tr(label))
            .collect::<Vec<_>>();
        let mode = gtk::DropDown::from_strings(&modes);
        mode.set_selected(config.menu_button_mode() as u32);
        Self::attach(&button_grid, 0, tr("button-layout"), &mode);

        let text = gtk::Entry::new();
        text.set_text(&config.custom_menu_label());
        text.set_placeholder_text(Some(tr("default-menu-label")));
        Self::attach(&button_grid, 1, tr("button-label"), &text);

        let icon = gtk::Entry::new();
        icon.set_text(&config.get(config::MENU_BUTTON_GROUP, "icon", config::MENU_ICON));
        icon.set_placeholder_text(Some(tr("icon-name-or-path")));
        Self::attach(&button_grid, 2, tr("button-icon"), &icon);

        let choices = [
            (tr("from-theme"), ""),
            (tr("application-grid"), config::MENU_ICON),
            (tr("application-launcher"), "system-run-symbolic"),
            (tr("main-menu"), "open-menu-symbolic"),
            (tr("favorites"), "starred-symbolic"),
        ];
        let titles = choices.iter().map(|(title, _)| *title).collect::<Vec<_>>();
        let presets = gtk::DropDown::from_strings(&titles);
        let value = icon.clone();
        presets.connect_selected_notify(move |control| {
            if let Some((_, name)) = choices
                .get(control.selected() as usize)
                .filter(|(_, name)| !name.is_empty())
            {
                value.set_text(name);
                control.set_selected(0);
            }
        });
        let file = gtk::Button::with_label(tr("from-file"));
        let owner = window.downgrade();
        let value = icon.clone();
        file.connect_clicked(move |_| {
            let Some(owner) = owner.upgrade() else { return };
            let filter = gtk::FileFilter::new();
            filter.set_name(Some(tr("png-and-svg-images")));
            filter.add_mime_type("image/png");
            filter.add_mime_type("image/svg+xml");
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&filter);
            let dialog = gtk::FileDialog::builder()
                .title(tr("choose-icon"))
                .filters(&filters)
                .default_filter(&filter)
                .build();
            let value = value.clone();
            dialog.open(Some(&owner), gio::Cancellable::NONE, move |result| {
                if let Ok(file) = result
                    && let Some(path) = file.path()
                {
                    value.set_text(&path.to_string_lossy());
                }
            });
        });
        let choose = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        choose.append(&presets);
        choose.append(&file);
        button_grid.attach(&choose, 1, 3, 1, 1);
        let (places_group, places) = Self::choices(
            config,
            "places",
            tr("places-and-shortcuts"),
            config::MENU_PLACES,
        );
        let (actions_group, actions) = Self::choices(
            config,
            "actions",
            tr("system-actions"),
            config::MENU_ACTIONS,
        );
        right_grid.attach(&places_group, 0, 0, 2, 1);
        right_grid.attach(&actions_group, 0, 1, 2, 1);
        let custom_places = CustomPlaces::attach(&right_grid, 2, window, config);
        Self {
            sizes,
            category_icons,
            mode,
            text,
            icon,
            places,
            custom_places,
            actions,
        }
    }

    fn choices(
        config: &Config,
        key: &str,
        caption: &str,
        options: &[(&'static str, &'static str)],
    ) -> (gtk::Expander, Vec<(&'static str, gtk::CheckButton)>) {
        let group = gtk::Expander::new(Some(caption));
        let grid = gtk::Grid::builder()
            .row_spacing(4)
            .column_spacing(18)
            .build();
        let enabled = config.menu_choices(key, options);
        let toggles = options
            .iter()
            .enumerate()
            .map(|(index, &(id, label))| {
                let toggle = gtk::CheckButton::with_label(tr(label));
                toggle.set_active(enabled.iter().any(|item| item == id));
                grid.attach(&toggle, (index % 2) as i32, (index / 2) as i32, 1, 1);
                (id, toggle)
            })
            .collect();
        group.set_child(Some(&grid));
        (group, toggles)
    }

    fn attach(grid: &gtk::Grid, row: i32, caption: &str, field: &impl IsA<gtk::Widget>) {
        let label = gtk::Label::new(Some(caption));
        label.set_xalign(0.0);
        label.set_mnemonic_widget(Some(field));
        grid.attach(&label, 0, row, 1, 1);
        field.set_hexpand(true);
        grid.attach(field, 1, row, 1, 1);
    }

    fn save(&self, config: &Config) {
        for (spec, spin) in &self.sizes {
            spin.update();
            config
                .keys
                .set_integer(spec.group, spec.key, spin.value_as_int());
        }
        let style = if self.category_icons.selected() == 1 {
            "full-color"
        } else {
            "symbolic"
        };
        config
            .keys
            .set_string(config::MENU_GROUP, "category-icons", style);
        let mode = config::MENU_MODES
            .get(self.mode.selected() as usize)
            .map_or("text", |(key, _)| *key);
        config
            .keys
            .set_string(config::MENU_BUTTON_GROUP, "mode", mode);
        config
            .keys
            .set_string(config::MENU_BUTTON_GROUP, "text", self.text.text().trim());
        config
            .keys
            .set_string(config::MENU_BUTTON_GROUP, "icon", self.icon.text().trim());
        let custom_places = self.custom_places.entries.borrow();
        let mut places = config.menu_places(&custom_places);
        let mut enabled: Vec<_> = self
            .places
            .iter()
            .filter_map(|(id, toggle)| toggle.is_active().then_some(*id))
            .collect();
        enabled.extend(custom_places.iter().map(|place| place.id.as_str()));
        Self::update_choices(&mut places, &enabled);
        config.keys.set_string("menu", "places", &places.join(", "));
        config.set_custom_places(&custom_places);
        let mut actions = config.menu_choices("actions", config::MENU_ACTIONS);
        let enabled: Vec<_> = self
            .actions
            .iter()
            .filter_map(|(id, toggle)| toggle.is_active().then_some(*id))
            .collect();
        Self::update_choices(&mut actions, &enabled);
        config
            .keys
            .set_string("menu", "actions", &actions.join(", "));
    }

    fn update_choices(order: &mut Vec<String>, enabled: &[&str]) {
        order.retain(|id| enabled.contains(&id.as_str()));
        for id in enabled {
            if !order.iter().any(|item| item == id) {
                order.push((*id).to_owned());
            }
        }
    }
}

pub struct Window {
    pub widget: glib::WeakRef<gtk::Window>,
    elements: Weak<ListEditor>,
    launchers: Weak<ListEditor>,
}

impl Window {
    pub fn sync_launcher_order(&self, previous: &[String], next: &[String]) {
        let Some(launchers) = self.launchers.upgrade() else {
            return;
        };
        if !launchers
            .rows
            .borrow()
            .iter()
            .map(|entry| &entry.id)
            .eq(previous)
        {
            return;
        }
        // Panel drag-and-drop moves one item without altering the set of launchers.
        if previous.len() != next.len() || previous == next {
            return;
        }
        for (target, id) in next.iter().enumerate() {
            let source = launchers
                .rows
                .borrow()
                .iter()
                .position(|entry| &entry.id == id);
            if let Some(source) = source.filter(|&source| source != target)
                && let Some(row) = launchers.list.row_at_index(source as i32)
            {
                launchers.move_row(&row, target);
            }
        }
    }

    pub fn update_placement(&self, id: &str, on_panel: bool) {
        if let Some(elements) = self.elements.upgrade()
            && let Some(toggle) = elements
                .rows
                .borrow()
                .iter()
                .find(|entry| entry.id == id)
                .and_then(|entry| entry.on_panel.as_ref())
        {
            toggle.set_active(on_panel);
        }
    }
}

fn section_heading(title: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(title));
    label.set_xalign(0.0);
    label.add_css_class("heading");
    label
}

fn form_grid() -> gtk::Grid {
    gtk::Grid::builder()
        .row_spacing(8)
        .column_spacing(16)
        .build()
}

fn scroll_page(content: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(content)
        .build()
}

fn about_page(stack: &gtk::Stack) {
    let about = gtk::Box::new(gtk::Orientation::Vertical, 12);
    let name = gtk::Label::new(Some(tr("labwc-panel")));
    name.add_css_class("title-2");
    name.set_xalign(0.0);
    about.append(&name);

    let details = form_grid();
    let version = gtk::Label::new(Some(env!("CARGO_PKG_VERSION")));
    version.set_selectable(true);
    let developer = gtk::Label::new(Some("@wintergreen-dream"));
    developer.set_selectable(true);
    let github = gtk::LinkButton::builder()
        .uri("https://github.com/wintergreen-dream/labwc-panel-gtk4")
        .label("wintergreen-dream/labwc-panel-gtk4")
        .build();
    for (index, (caption, value)) in [
        (tr("about-version"), version.upcast::<gtk::Widget>()),
        (tr("about-developer"), developer.upcast()),
        ("GitHub", github.upcast()),
    ]
    .into_iter()
    .enumerate()
    {
        let label = gtk::Label::new(Some(caption));
        label.set_xalign(0.0);
        details.attach(&label, 0, index as i32, 1, 1);
        value.set_halign(gtk::Align::Start);
        details.attach(&value, 1, index as i32, 1, 1);
    }
    about.append(&details);
    stack.add_titled(&scroll_page(&about), Some("about"), tr("about-panel"));
}

pub fn open(
    config: Rc<Config>,
    backup: Option<PathBuf>,
    apply: impl Fn() + 'static,
    restored: impl Fn(PathBuf) + 'static,
) -> Window {
    let window = gtk::Window::builder()
        .title(tr("panel-settings"))
        .default_width(840)
        .default_height(535)
        .build();
    window.set_widget_name("labwc-panel-settings");
    super::themes::refresh_panel_accent(&config);
    let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
    root.set_margin_start(12);
    root.set_margin_end(12);
    root.set_margin_top(12);
    root.set_margin_bottom(12);
    window.set_child(Some(&root));
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    content.set_vexpand(true);
    let stack = gtk::Stack::builder().hexpand(true).vexpand(true).build();
    let sidebar = gtk::StackSidebar::builder().stack(&stack).build();
    content.append(&sidebar);
    content.append(&gtk::Separator::new(gtk::Orientation::Vertical));
    content.append(&stack);
    root.append(&content);

    let status = gtk::Label::new(None);
    status.set_wrap(true);
    status.set_xalign(0.0);
    status.set_hexpand(true);
    let undo = Undo::new(&status);
    let elements = ListEditor::new(undo.clone(), Some(config.clone()));
    let tab = gtk::Box::new(gtk::Orientation::Vertical, 6);
    stack.add_titled(&tab, Some("elements"), tr("items"));
    for id in config.layout() {
        let caption = config::COMPONENTS
            .iter()
            .find(|(key, _)| *key == id)
            .map_or(id.as_str(), |(_, title)| tr(title));
        elements.append(id.clone(), caption);
    }
    let placement_hint = gtk::Label::new(Some(tr("uncheck-on-panel-to-move-an-indicator-to-the")));
    placement_hint.add_css_class("dim-label");
    placement_hint.set_wrap(true);
    placement_hint.set_xalign(0.0);
    let add_element = elements.add_button(
        config::COMPONENTS
            .iter()
            .map(|(id, label)| (id.to_string(), tr(label).to_owned()))
            .collect(),
    );

    add_element.set_label(tr("add-item"));
    elements.attach(&tab, &add_element);
    tab.append(&placement_hint);

    let appearance = form_grid();
    let languages = super::i18n::languages();
    let names: Vec<_> = languages.iter().map(|(_, name)| name.as_str()).collect();
    let interface_language = gtk::DropDown::from_strings(&names);
    let language = config.get(super::i18n::GROUP, super::i18n::KEY, "en");
    interface_language.set_selected(
        languages
            .iter()
            .position(|(code, _)| code == &language)
            .or_else(|| languages.iter().position(|(code, _)| code == "en"))
            .unwrap_or(0) as u32,
    );
    MenuFields::attach(
        &appearance,
        8,
        tr("interface-language"),
        &interface_language,
    );
    let language_hint = gtk::Label::new(Some(tr("restart-for-language")));
    language_hint.set_wrap(true);
    language_hint.set_xalign(0.0);
    language_hint.add_css_class("dim-label");
    appearance.attach(&language_hint, 0, 9, 2, 1);

    appearance.attach(
        &section_heading(tr("panel-and-window-button-sizes")),
        0,
        0,
        2,
        1,
    );
    let icons_heading = section_heading(tr("icon-sizes-px"));
    icons_heading.set_margin_top(8);
    appearance.attach(&icons_heading, 0, 4, 2, 1);
    stack.add_titled(
        &scroll_page(&appearance),
        Some("appearance"),
        tr("appearance"),
    );
    let width = gtk::SpinButton::with_range(48.0, 512.0, 1.0);
    let height = gtk::SpinButton::with_range(16.0, 128.0, 1.0);
    let edges = config::PanelEdge::ALL;
    let edge = gtk::DropDown::from_strings(&edges.map(|edge| tr(edge.label())));
    let selected = edges.iter().position(|edge| *edge == config.panel_edge()).unwrap_or(0);
    edge.set_selected(selected as u32);
    MenuFields::attach(&appearance, 1, tr("panel-edge"), &edge);
    width.set_value(f64::from(config.task_width()));
    height.set_value(f64::from(config.height()));
    for (spin, override_value) in [
        (&width, config.options.task_width),
        (&height, config.options.height),
    ] {
        if override_value.is_some() {
            spin.set_sensitive(false);
            spin.set_tooltip_text(Some(tr("size-was-set-at-panel-startup")));
        }
    }
    if config.options.task_width.is_none() {
        let width = width.clone();
        let update = move |edge: &gtk::DropDown| {
            width.set_sensitive(!edges.get(edge.selected() as usize).is_some_and(|edge| edge.vertical()));
        };
        update(&edge);
        edge.connect_selected_notify(update);
    }
    let current_output = gtk::CheckButton::with_label(tr("taskbar-current-output"));
    current_output.set_active(config.taskbar_current_output());
    appearance.attach(&current_output, 0, 10, 2, 1);
    let icon_sizes: Vec<_> = config::PANEL_ICON_SIZES
        .iter()
        .map(|&(id, caption, default)| {
            let spin = gtk::SpinButton::with_range(8.0, 96.0, 1.0);
            spin.set_value(f64::from(config.icon_size(id, default)));
            (id, tr(caption), spin)
        })
        .collect();
    for (i, (caption, spin)) in [
        (tr("panel-thickness-px"), &height),
        (tr("window-button-width-px"), &width),
    ]
    .into_iter()
    .enumerate()
    {
        MenuFields::attach(&appearance, 2 + i as i32, caption, spin);
    }
    for (i, (_, caption, spin)) in icon_sizes.iter().enumerate() {
        MenuFields::attach(&appearance, 5 + i as i32, caption, spin);
    }
    let tab = gtk::Box::new(gtk::Orientation::Vertical, 6);
    stack.add_titled(&tab, Some("launchers"), tr("shortcuts"));
    let launchers = ListEditor::new(undo.clone(), None);
    let mut available = vec![
        ("@files".to_owned(), tr("files").to_owned()),
        ("@terminal".into(), tr("terminal").into()),
        ("@browser".into(), tr("browser").into()),
    ];
    available.extend(
        apps::entries()
            .into_iter()
            .filter_map(|app| Some((app.id()?.to_string(), app.display_name().to_string()))),
    );
    for id in config.launchers() {
        let label = available
            .iter()
            .find(|(key, _)| key == &id)
            .map_or(id.as_str(), |(_, label)| label.as_str());
        launchers.append(id.clone(), label);
    }
    let add_launcher = launchers.add_button(available);
    add_launcher.set_label(tr("add-shortcut"));
    launchers.attach(&tab, &add_launcher);
    let indicators = gtk::Box::new(gtk::Orientation::Vertical, 6);
    stack.add_titled(
        &scroll_page(&indicators),
        Some("indicators"),
        tr("indicators"),
    );
    let clock_title = gtk::Label::new(Some(tr("clock-and-date")));
    clock_title.set_xalign(0.0);
    clock_title.add_css_class("heading");
    indicators.append(&clock_title);
    let formats: Vec<_> = config::CLOCK_FORMATS
        .iter()
        .map(|(_, label)| tr(label))
        .collect();
    let clock_format = gtk::DropDown::from_strings(&formats);
    clock_format.update_property(&[gtk::accessible::Property::Label(tr(
        "clock-and-date-format",
    ))]);
    clock_format.set_selected(config.clock_format() as u32);
    indicators.append(&clock_format);
    let clock_seconds = gtk::CheckButton::with_label(tr("show-seconds"));
    clock_seconds.set_active(config.clock_seconds());
    clock_seconds.set_sensitive(clock_format.selected() != 3);
    let seconds = clock_seconds.clone();
    clock_format
        .connect_selected_notify(move |format| seconds.set_sensitive(format.selected() != 3));
    indicators.append(&clock_seconds);
    let monitor_title = gtk::Label::new(Some(tr("system-load")));
    monitor_title.set_xalign(0.0);
    monitor_title.add_css_class("heading");
    indicators.append(&monitor_title);
    let modes: Vec<_> = config::MONITOR_MODES
        .iter()
        .map(|(_, label)| tr(label))
        .collect();
    let monitor_mode = gtk::DropDown::from_strings(&modes);
    monitor_mode.set_selected(config.monitor_mode() as u32);
    monitor_mode.update_property(&[gtk::accessible::Property::Label(tr(
        "system-load-indicator-display",
    ))]);
    indicators.append(&monitor_mode);
    let monitor_disks = gtk::CheckButton::with_label(tr("show-disk-space"));
    monitor_disks.set_active(config.monitor_disks());
    indicators.append(&monitor_disks);
    let battery_title = gtk::Label::new(Some(tr("battery")));
    battery_title.set_xalign(0.0);
    battery_title.add_css_class("heading");
    indicators.append(&battery_title);
    let battery_low = gtk::SpinButton::with_range(0.0, 100.0, 1.0);
    battery_low.set_value(f64::from(config.battery_threshold()));
    battery_low.update_property(&[gtk::accessible::Property::Label(tr(
        "low-battery-warning-threshold",
    ))]);
    let battery_warning = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    battery_warning.append(&gtk::Label::new(Some(tr("warning-threshold"))));
    battery_warning.append(&battery_low);
    battery_warning.set_tooltip_text(Some(tr("set-to-0-to-disable-the-warning")));
    indicators.append(&battery_warning);
    let window_handle = Window {
        widget: window.downgrade(),
        elements: Rc::downgrade(&elements),
        launchers: Rc::downgrade(&launchers),
    };
    let menu_fields = MenuFields::add_page(&stack, &window, &config);
    let (locking, desktop_fields) = super::desktop_session::Settings::new(&config);
    stack.add_titled(
        &scroll_page(&locking),
        Some("locking"),
        tr("display-locking"),
    );
    let apply = Rc::new(apply);
    let on_display_save = apply.clone();
    super::displays::add_page(&stack, &window, config.clone(), move || on_display_save());
    let theme_pages = super::themes::add_page(&stack, config.clone());
    let theme_tabs = theme_pages.tabs.clone();
    backup_page(&stack, &window, config.clone(), backup.as_deref(), restored);
    about_page(&stack);
    let save = gtk::Button::with_label(tr("apply"));
    let message = status.clone();
    let undo_button = undo.button.clone();
    save.add_css_class("suggested-action");
    let settings_stack = stack.downgrade();
    save.connect_clicked(move |_| {
        if settings_stack
            .upgrade()
            .and_then(|stack| stack.visible_child_name())
            .as_deref()
            == Some("themes")
        {
            theme_pages.apply(&config, &*apply);
            return;
        }
        height.update();
        width.update();
        for (_, _, spin) in &icon_sizes {
            spin.update();
        }
        let result = config.update(|candidate| {
            if let Some(edge) = edges.get(edge.selected() as usize) {
                candidate.keys.set_string("panel", "edge", edge.key());
            }
            if config.options.height.is_none() {
                candidate
                    .keys
                    .set_integer("panel", "height", height.value_as_int());
            }
            if config.options.task_width.is_none() {
                candidate
                    .keys
                    .set_integer("panel", "task-width", width.value_as_int());
            }
            candidate.keys.set_boolean("panel", "taskbar-current-output", current_output.is_active());
            candidate
                .keys
                .set_string("panel", "layout", &elements.values());
            candidate
                .keys
                .set_string("launchers", "items", &launchers.values());
            let mut hidden = candidate.tray_items();
            for entry in elements.rows.borrow().iter() {
                if let Some(toggle) = &entry.on_panel {
                    config::set_tray_placement(&mut hidden, &entry.id, !toggle.is_active());
                }
            }
            candidate
                .keys
                .set_string("tray", "items", &hidden.join(", "));
            if let Some((mode, _)) = config::MONITOR_MODES.get(monitor_mode.selected() as usize) {
                candidate.keys.set_string("monitor", "mode", mode);
            }
            candidate
                .keys
                .set_boolean("monitor", "disks", monitor_disks.is_active());
            battery_low.update();
            candidate
                .keys
                .set_integer("battery", "low", battery_low.value_as_int());
            for (id, _, spin) in &icon_sizes {
                candidate.keys.set_integer("panel", id, spin.value_as_int());
            }
            if let Some((format, _)) = config::CLOCK_FORMATS.get(clock_format.selected() as usize) {
                candidate.keys.set_string("clock", "format", format);
            }
            candidate
                .keys
                .set_boolean("clock", "seconds", clock_seconds.is_active());
            if let Some((code, _)) = languages.get(interface_language.selected() as usize) {
                candidate
                    .keys
                    .set_string(super::i18n::GROUP, super::i18n::KEY, code);
            }
            menu_fields.save(candidate);
            desktop_fields.save(candidate);
        });
        match result {
            Ok(()) => {
                undo.clear();
                apply();
                message.remove_css_class("error");
                message.set_text(tr("settings-applied-and-saved"));
            }
            Err(error) => {
                message.add_css_class("error");
                message.set_text(&tr_format(
                    "could-not-save-settings",
                    &[("error", format!("{}", error))],
                ));
            }
        }
    });
    let footer = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let theme_spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    theme_spacer.set_hexpand(true);
    theme_spacer.set_visible(false);
    footer.append(&theme_spacer);
    footer.append(&status);
    footer.append(&undo_button);
    footer.append(&save);
    let divider = gtk::Separator::new(gtk::Orientation::Horizontal);
    let update_footer = {
        let footer = footer.downgrade();
        let divider = divider.downgrade();
        let stack = stack.downgrade();
        let tabs = theme_tabs.downgrade();
        let save = save.downgrade();
        let status = status.downgrade();
        let spacer = theme_spacer.downgrade();
        let undo_button = undo_button.downgrade();
        move || {
            let (Some(stack), Some(tabs), Some(save), Some(status), Some(spacer), Some(undo)) = (
                stack.upgrade(),
                tabs.upgrade(),
                save.upgrade(),
                status.upgrade(),
                spacer.upgrade(),
                undo_button.upgrade(),
            ) else {
                return;
            };
            let page = stack.visible_child_name();
            let about = page.as_deref() == Some("about");
            if let (Some(footer), Some(divider)) = (footer.upgrade(), divider.upgrade()) {
                footer.set_visible(!about);
                divider.set_visible(!about);
            }
            let themes = page.as_deref() == Some("themes");
            let displays = page.as_deref() == Some("displays");
            save.set_visible(!displays);
            let label = if themes {
                match tabs.visible_child_name().as_deref() {
                    Some("menu-colors") => tr("apply-colors"),
                    Some("font") => tr("apply-font"),
                    _ => tr("apply-theme"),
                }
            } else {
                tr("apply")
            };
            save.set_label(label);
            status.set_visible(!themes && !displays);
            spacer.set_visible(themes);
            undo.set_child_visible(!themes && !displays);
        }
    };
    let on_page = update_footer.clone();
    stack.connect_visible_child_name_notify(move |_| on_page());
    theme_tabs.connect_visible_child_name_notify(move |_| update_footer());
    root.append(&divider);
    root.append(&footer);
    if backup.is_some() {
        stack.set_visible_child_name("backups");
    }
    window.present();
    window_handle
}

fn backup_page(
    stack: &gtk::Stack,
    window: &gtk::Window,
    config: Rc<Config>,
    backup: Option<&Path>,
    restored: impl Fn(PathBuf) + 'static,
) {
    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    let intro = gtk::Label::new(Some(tr("save-the-applied-panel-settings-to-an-ini-file")));
    intro.set_xalign(0.0);
    intro.set_wrap(true);
    body.append(&intro);
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let export = gtk::Button::with_label(tr("save-backup"));
    let import = gtk::Button::with_label(tr("restore-from-file"));
    buttons.append(&export);
    buttons.append(&import);
    body.append(&buttons);
    let message = gtk::Label::new(None);
    message.set_wrap(true);
    message.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    message.set_selectable(true);
    message.set_xalign(0.0);
    if let Some(backup) = backup {
        file_status(
            &message,
            Ok(tr_format(
                "settings-restored-previous-settings-backed-up-to",
                &[("a1", format!("{}", backup.display()))],
            )),
        );
    }
    body.append(&message);

    let owner = window.downgrade();
    let export_config = config.clone();
    let export_message = message.clone();
    export.connect_clicked(move |_| {
        let Some(window) = owner.upgrade() else {
            return;
        };
        let dialog = gtk::FileDialog::builder()
            .title(tr("save-settings-backup"))
            .initial_name("labwc-panel.ini")
            .modal(true)
            .build();
        let config = export_config.clone();
        let status = export_message.clone();
        let owner = window.downgrade();
        dialog.save(Some(&window), gio::Cancellable::NONE, move |result| {
            if !owner.upgrade().is_some_and(|window| window.is_visible()) {
                return;
            }
            if let Some(path) = chosen_path(result, &status) {
                file_status(
                    &status,
                    config
                        .export(&path)
                        .map(|()| {
                            tr_format("backup-saved-to", &[("a1", format!("{}", path.display()))])
                        })
                        .map_err(|error| {
                            tr_format("could-not-save-backup", &[("error", format!("{}", error))])
                        }),
                );
            }
        });
    });

    let owner = window.downgrade();
    let restored = Rc::new(restored);
    import.connect_clicked(move |_| {
        let Some(window) = owner.upgrade() else {
            return;
        };
        let dialog = gtk::FileDialog::builder()
            .title(tr("choose-a-panel-settings-backup"))
            .modal(true)
            .build();
        let config = config.clone();
        let status = message.clone();
        let restored = restored.clone();
        let owner = window.downgrade();
        dialog.open(Some(&window), gio::Cancellable::NONE, move |result| {
            let Some(window) = owner.upgrade().filter(|window| window.is_visible()) else {
                return;
            };
            let Some(path) = chosen_path(result, &status) else {
                return;
            };
            let confirmation = gtk::AlertDialog::builder()
                .message(tr("restore-panel-settings"))
                .detail(tr_format(
                    "file-will-replace-your-current-settings-the-panel-will",
                    &[("a1", format!("{}", path.display()))],
                ))
                .buttons([tr("cancel"), tr("restore-2")])
                .default_button(0)
                .cancel_button(0)
                .modal(true)
                .build();
            confirmation.choose(Some(&window), gio::Cancellable::NONE, move |choice| {
                let Some(window) = owner.upgrade().filter(|window| window.is_visible()) else {
                    return;
                };
                if choice != Ok(1) {
                    return;
                }
                match config.restore_from(&path) {
                    Ok(backup) => {
                        window.destroy();
                        restored(backup);
                    }
                    Err(error) => file_status(
                        &status,
                        Err(tr_format(
                            "could-not-restore-settings",
                            &[("error", format!("{}", error))],
                        )),
                    ),
                }
            });
        });
    });
    let page = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&body)
        .build();
    stack.add_titled(&page, Some("backups"), tr("backups"));
}

fn chosen_path(result: Result<gio::File, glib::Error>, status: &gtk::Label) -> Option<PathBuf> {
    match result {
        Ok(file) => match file.path() {
            Some(path) => Some(path),
            None => {
                file_status(status, Err(tr("choose-a-local-file").into()));
                None
            }
        },
        Err(error)
            if error.matches(gtk::DialogError::Dismissed)
                || error.matches(gtk::DialogError::Cancelled) =>
        {
            None
        }
        Err(error) => {
            file_status(status, Err(error.to_string()));
            None
        }
    }
}

fn file_status(status: &gtk::Label, result: Result<String, String>) {
    match result {
        Ok(message) => {
            status.remove_css_class("error");
            status.set_text(&message);
        }
        Err(message) => {
            status.add_css_class("error");
            status.set_text(&message);
        }
    }
}
