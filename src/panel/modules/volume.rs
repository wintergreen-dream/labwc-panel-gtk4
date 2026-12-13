use super::{WheelSlider, button, popup_body, popup_heading, scroll, volume_scale};
use crate::panel::i18n::text as tr;
use crate::panel::{gesture, keyboard_popover_toggle, popover, suppress_tooltip};
use gtk::{glib, prelude::*};
use libpulse_binding::{
    callbacks::ListResult,
    context::{
        Context, FlagSet, State,
        subscribe::{Facility, InterestMaskSet},
    },
    volume::{ChannelVolumes, Volume as Level},
};
use libpulse_glib_binding::Mainloop;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

#[derive(Clone, PartialEq)]
struct Device {
    id: String,
    name: String,
    level: ChannelVolumes,
    muted: bool,
}

impl Device {
    fn percent(&self) -> i32 {
        (f64::from(self.level.max().0) * 100.0 / f64::from(Level::NORMAL.0)).round() as i32
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Output,
    Input,
}

impl Kind {
    fn mask(self) -> InterestMaskSet {
        match self {
            Self::Output => InterestMaskSet::SINK,
            Self::Input => InterestMaskSet::SOURCE,
        }
    }
}

const AUDIO_STATE: InterestMaskSet = InterestMaskSet::SINK
    .union(InterestMaskSet::SOURCE)
    .union(InterestMaskSet::SERVER);

struct Devices {
    list: RefCell<Vec<Device>>,
    default: RefCell<Option<String>>,
    names: gtk::StringList,
    select: gtk::DropDown,
    scale: gtk::Scale,
    mute: gtk::CheckButton,
}

impl Devices {
    fn new(body: &gtk::Box, title: &str, mute_text: &str) -> Self {
        let heading = popup_heading(title);
        body.append(&heading);
        let names = gtk::StringList::new(&[]);
        let select = gtk::DropDown::new(Some(names.clone()), None::<gtk::Expression>);
        body.append(&select);
        let scale = volume_scale(0.0);
        body.append(&scale);
        let mute = gtk::CheckButton::with_label(mute_text);
        body.append(&mute);
        Self {
            list: RefCell::new(Vec::new()),
            default: RefCell::new(None),
            names,
            select,
            scale,
            mute,
        }
    }

    fn current(&self) -> Option<Device> {
        let default = self.default.borrow();
        self.list
            .borrow()
            .iter()
            .find(|d| default.as_ref() == Some(&d.id))
            .cloned()
    }

    fn update(&self, ready: bool) {
        let list = self.list.borrow();
        let names = list.iter().map(|d| d.name.as_str()).collect::<Vec<_>>();
        if self.names.n_items() != names.len() as u32
            || names
                .iter()
                .enumerate()
                .any(|(i, name)| self.names.string(i as u32).as_deref() != Some(name))
        {
            self.names.splice(0, self.names.n_items(), &names);
        }
        self.select.set_sensitive(ready && !list.is_empty());
        let default = self.default.borrow();
        let index = list.iter().position(|d| default.as_ref() == Some(&d.id));
        self.select
            .set_selected(index.map_or(gtk::INVALID_LIST_POSITION, |index| index as u32));
        let available = ready && index.is_some();
        self.scale.set_sensitive(available);
        self.mute.set_sensitive(available);
        if let Some(device) = index.and_then(|i| list.get(i)) {
            self.scale.set_value(f64::from(device.percent()));
            self.mute.set_active(device.muted);
        }
    }
}

pub struct Volume {
    // Keep the context ahead of the GLib loop so it disconnects before the loop is dropped.
    context: RefCell<Option<Context>>,
    loop_: Option<Mainloop>,
    control: gtk::Button,
    icon: gtk::Image,
    popup: glib::WeakRef<gtk::Popover>,
    output: Devices,
    input: Devices,
    message: gtk::Label,
    wheel: WheelSlider,
    internal: Cell<bool>,
    ready: Cell<bool>,
    refresh_pending: Cell<InterestMaskSet>,
}

pub fn start(win: &gtk::Window, height: i32) -> (gtk::Button, Rc<Volume>) {
    let (control, icon) = button(height, "volume", "audio-volume-muted-symbolic", tr("sound"));
    let popup = popover(&control);
    popup.set_widget_name("labwc-volume");
    suppress_tooltip(&control, &popup);
    let body = popup_body(&popup);
    let output = Devices::new(&body, tr("audio-output"), tr("mute-audio"));
    let input = Devices::new(&body, tr("microphone"), tr("mute-microphone"));
    let message = gtk::Label::new(None);
    message.set_wrap(true);
    message.set_max_width_chars(36);
    body.append(&message);
    let volume = Rc::new(Volume {
        context: RefCell::new(None),
        loop_: Mainloop::new(None),
        icon,
        control: control.clone(),
        popup: popup.downgrade(),
        output,
        input,
        message,
        wheel: WheelSlider::new(&control, "labwc-volume-wheel", tr("volume"), 0.0),
        internal: Cell::new(false),
        ready: Cell::new(false),
        refresh_pending: Cell::new(InterestMaskSet::empty()),
    });
    let open = keyboard_popover_toggle(win, &popup);
    let weak = Rc::downgrade(&volume);
    let show = move || {
        if let Some(volume) = weak.upgrade() {
            volume.wheel.popup.popdown();
            open();
        }
    };
    control.connect_clicked(move |_| show());
    let weak = Rc::downgrade(&volume);
    let middle = gesture(2);
    middle.connect_released(move |_, _, _, _| {
        if let Some(volume) = weak.upgrade()
            && let Some(device) = volume.output.current()
        {
            volume.set_mute(Kind::Output, !device.muted);
        }
    });
    control.add_controller(middle);

    let weak = Rc::downgrade(&volume);
    scroll(&control, move |steps| {
        if let Some(volume) = weak.upgrade()
            && let Some(device) = volume.output.current()
        {
            volume.set_level(Kind::Output, device.percent() + steps * 5);
            if !volume.popup_visible() {
                volume.wheel.show();
            }
        }
    });
    for kind in [Kind::Output, Kind::Input] {
        let devices = volume.devices(kind);
        let weak = Rc::downgrade(&volume);
        devices.select.connect_selected_notify(move |select| {
            if let Some(volume) = weak.upgrade()
                && !volume.internal.get()
            {
                volume.select_device(kind, select.selected() as usize);
            }
        });
        let weak = Rc::downgrade(&volume);
        devices.scale.connect_value_changed(move |scale| {
            if let Some(volume) = weak.upgrade()
                && !volume.internal.get()
            {
                volume.set_level(kind, scale.value().round() as i32);
            }
        });
        let weak = Rc::downgrade(&volume);
        devices.mute.connect_toggled(move |mute| {
            if let Some(volume) = weak.upgrade()
                && !volume.internal.get()
            {
                volume.set_mute(kind, mute.is_active());
            }
        });
    }
    let weak = Rc::downgrade(&volume);
    volume.wheel.scale.connect_value_changed(move |scale| {
        if let Some(volume) = weak.upgrade()
            && !volume.internal.get()
        {
            volume.set_level(Kind::Output, scale.value().round() as i32);
            volume.wheel.schedule_hide();
        }
    });
    volume.update();
    volume.connect_audio();
    (control, volume)
}

impl Volume {
    fn retry_audio(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_secs(3), move || {
            if let Some(volume) = weak.upgrade()
                && volume.context.borrow().is_none()
            {
                volume.connect_audio();
            }
        });
    }

    fn connect_audio(self: &Rc<Self>) {
        let Some(mut context) = self
            .loop_
            .as_ref()
            .and_then(|loop_| Context::new(loop_, "labwc-panel"))
        else {
            return;
        };
        let weak = Rc::downgrade(self);
        context.set_state_callback(Some(Box::new(move || {
            let weak = weak.clone();
            // PulseAudio can report several states while connect() is still on the stack.
            glib::idle_add_local_once(move || {
                if let Some(volume) = weak.upgrade() {
                    volume.connection_changed();
                }
            });
        })));
        if context.connect(None, FlagSet::NOAUTOSPAWN, None).is_ok() {
            self.context.replace(Some(context));
        } else {
            self.retry_audio();
        }
    }

    fn connection_changed(self: &Rc<Self>) {
        let state = self.context.borrow().as_ref().map(Context::get_state);
        match state {
            Some(State::Ready) if !self.ready.replace(true) => {
                let mut context = self.context.borrow_mut();
                let context = context.as_mut().unwrap();
                let weak = Rc::downgrade(self);
                context.set_subscribe_callback(Some(Box::new(move |facility, _, _| {
                    if let (Some(volume), Some(facility)) = (weak.upgrade(), facility) {
                        let mask = facility.to_interest_mask();
                        volume.schedule_refresh(if facility == Facility::Server {
                            AUDIO_STATE
                        } else {
                            mask
                        });
                    }
                })));
                context.subscribe(AUDIO_STATE, |_| {});
                self.message.set_visible(false);
                self.schedule_refresh(AUDIO_STATE);
            }
            Some(State::Failed | State::Terminated) => {
                self.context.take();
                self.ready.set(false);
                for devices in [&self.output, &self.input] {
                    devices.list.borrow_mut().clear();
                    devices.default.take();
                }
                self.update();
                self.retry_audio();
            }
            _ => {}
        }
    }

    fn schedule_refresh(self: &Rc<Self>, mask: InterestMaskSet) {
        let pending = self.refresh_pending.get();
        self.refresh_pending.set(pending | mask);
        if !pending.is_empty() {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(65), move || {
            if let Some(volume) = weak.upgrade() {
                let mask = volume.refresh_pending.replace(InterestMaskSet::empty());
                volume.refresh(mask);
            }
        });
    }

    fn refresh(self: &Rc<Self>, mask: InterestMaskSet) {
        let context = self.context.borrow();
        let Some(context) = context.as_ref().filter(|_| self.ready.get()) else {
            return;
        };
        if mask.contains(InterestMaskSet::SERVER) {
            let weak = Rc::downgrade(self);
            context.introspect().get_server_info(move |server| {
                if let Some(volume) = weak.upgrade() {
                    volume
                        .output
                        .default
                        .replace(server.default_sink_name.as_deref().map(str::to_owned));
                    volume
                        .input
                        .default
                        .replace(server.default_source_name.as_deref().map(str::to_owned));
                    volume.update();
                }
            });
        }
        if mask.contains(InterestMaskSet::SINK) {
            let weak = Rc::downgrade(self);
            let mut outputs = Vec::new();
            context
                .introspect()
                .get_sink_info_list(move |result| match result {
                    ListResult::Item(info) => {
                        if let Some(id) = info.name.as_deref() {
                            outputs.push(Device {
                                id: id.into(),
                                name: info.description.as_deref().unwrap_or(id).into(),
                                level: info.volume,
                                muted: info.mute,
                            });
                        }
                    }
                    ListResult::End => {
                        if let Some(volume) = weak.upgrade()
                            && *volume.output.list.borrow() != outputs
                        {
                            volume.output.list.replace(std::mem::take(&mut outputs));
                            volume.update();
                        }
                    }
                    ListResult::Error => {}
                });
        }
        if mask.contains(InterestMaskSet::SOURCE) {
            let weak = Rc::downgrade(self);
            let mut inputs = Vec::new();
            context
                .introspect()
                .get_source_info_list(move |result| match result {
                    ListResult::Item(info) if info.monitor_of_sink.is_none() => {
                        if let Some(id) = info.name.as_deref() {
                            inputs.push(Device {
                                id: id.into(),
                                name: info.description.as_deref().unwrap_or(id).into(),
                                level: info.volume,
                                muted: info.mute,
                            });
                        }
                    }
                    ListResult::End => {
                        if let Some(volume) = weak.upgrade()
                            && *volume.input.list.borrow() != inputs
                        {
                            volume.input.list.replace(std::mem::take(&mut inputs));
                            volume.update();
                        }
                    }
                    _ => {}
                });
        }
    }

    fn devices(&self, kind: Kind) -> &Devices {
        match kind {
            Kind::Output => &self.output,
            Kind::Input => &self.input,
        }
    }

    fn popup_visible(&self) -> bool {
        self.popup.upgrade().is_some_and(|popup| popup.is_visible())
    }

    fn confirmed(self: &Rc<Self>, mask: InterestMaskSet) -> impl FnMut(bool) + 'static + use<> {
        let weak = Rc::downgrade(self);
        move |success| {
            if let Some(volume) = weak.upgrade() {
                volume.message.set_text(if success {
                    ""
                } else {
                    tr("the-audio-service-rejected-the-change")
                });
                volume.message.set_visible(!success);
                if !success {
                    volume.update();
                }
                volume.schedule_refresh(mask);
            }
        }
    }

    fn select_device(self: &Rc<Self>, kind: Kind, index: usize) {
        let Some(device) = self.devices(kind).list.borrow().get(index).cloned() else {
            return;
        };
        if let Some(context) = self
            .context
            .borrow_mut()
            .as_mut()
            .filter(|_| self.ready.get())
        {
            match kind {
                Kind::Output => {
                    context.set_default_sink(&device.id, self.confirmed(InterestMaskSet::SERVER));
                }
                Kind::Input => {
                    context.set_default_source(&device.id, self.confirmed(InterestMaskSet::SERVER));
                }
            }
        }
    }

    fn set_level(self: &Rc<Self>, kind: Kind, percent: i32) {
        let devices = self.devices(kind);
        let default = devices.default.borrow();
        let mut list = devices.list.borrow_mut();
        let Some(device) = list.iter_mut().find(|d| default.as_ref() == Some(&d.id)) else {
            return;
        };
        let target =
            Level((u64::from(Level::NORMAL.0) * percent.clamp(0, 100) as u64 / 100) as u32);
        let mut levels = device.level;
        if levels.max() == Level::MUTED {
            levels.set(levels.len(), target);
        } else {
            levels.scale(target);
        }
        if let Some(context) = self.context.borrow().as_ref().filter(|_| self.ready.get()) {
            let mut controller = context.introspect();
            let callback: Option<Box<dyn FnMut(bool)>> =
                Some(Box::new(self.confirmed(kind.mask())));
            match kind {
                Kind::Output => {
                    controller.set_sink_volume_by_name(&device.id, &levels, callback);
                }
                Kind::Input => {
                    controller.set_source_volume_by_name(&device.id, &levels, callback);
                }
            }
            device.level = levels;
        }
        drop(list);
        drop(default);
        self.update();
    }

    fn set_mute(self: &Rc<Self>, kind: Kind, muted: bool) {
        if let Some(device) = self.devices(kind).current()
            && let Some(context) = self.context.borrow().as_ref().filter(|_| self.ready.get())
        {
            let mut controller = context.introspect();
            let callback: Option<Box<dyn FnMut(bool)>> =
                Some(Box::new(self.confirmed(kind.mask())));
            match kind {
                Kind::Output => {
                    controller.set_sink_mute_by_name(&device.id, muted, callback);
                }
                Kind::Input => {
                    controller.set_source_mute_by_name(&device.id, muted, callback);
                }
            }
        }
    }

    fn update(&self) {
        let ready = self.ready.get();
        let output = self.output.current();
        let (icon, text) = output.as_ref().map_or_else(
            || {
                (
                    "audio-volume-muted-symbolic",
                    tr("audio-output-unavailable").into(),
                )
            },
            |device| {
                let level = device.percent();
                let icon = match (device.muted, level) {
                    (true, _) | (_, 0) => "audio-volume-muted-symbolic",
                    (_, 1..=33) => "audio-volume-low-symbolic",
                    (_, 34..=66) => "audio-volume-medium-symbolic",
                    _ => "audio-volume-high-symbolic",
                };
                (
                    icon,
                    format!(
                        "{} · {level}%{}",
                        device.name,
                        if device.muted { tr("muted") } else { "" }
                    ),
                )
            },
        );
        self.internal.set(true);
        self.output.update(ready);
        self.input.update(ready);
        self.wheel.scale.set_sensitive(ready && output.is_some());
        if let Some(output) = output {
            self.wheel.scale.set_value(f64::from(output.percent()));
        }
        self.internal.set(false);
        if self.icon.icon_name().as_deref() != Some(icon) {
            self.icon.set_icon_name(Some(icon));
        }
        if self.control.tooltip_text().as_deref() != Some(text.as_str()) {
            self.control.set_tooltip_text(Some(&text));
            self.control
                .set_has_tooltip(!self.popup_visible() && !self.wheel.popup.is_visible());
        }
        if !ready {
            self.message
                .set_text(tr("no-connection-to-pulseaudio-pipewire-pulse"));
            self.message.set_visible(true);
        }
    }
}
