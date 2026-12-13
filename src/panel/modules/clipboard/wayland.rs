use super::{Clipboard, Controls, Payload, State, send};
use gtk::glib;
use std::{
    cell::RefCell,
    os::fd::{AsFd, AsRawFd},
    rc::{Rc, Weak},
    sync::{Arc, Mutex},
};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop, event_created_child,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_registry::WlRegistry, wl_seat::WlSeat},
};

type OfferData = Mutex<Vec<String>>;
type SourceData = Arc<Payload>;

pub(super) enum Backend {
    Ext(ext::Manager, ext::Device),
    Wlr(wlr::Manager, wlr::Device),
}

impl Backend {
    pub(super) fn clear(&self) {
        match self {
            Self::Ext(_, device) => device.set_selection(None),
            Self::Wlr(_, device) => device.set_selection(None),
        }
    }

    pub(super) fn publish(&self, queue: &QueueHandle<State>, own_mime: &str, data: Payload) {
        let data = Arc::new(data);
        match self {
            Self::Ext(manager, device) => {
                let source = manager.create_data_source(queue, data.clone());
                for (mime, _) in data.iter() {
                    source.offer(mime.clone());
                }
                source.offer(own_mime.into());
                device.set_selection(Some(&source));
            }
            Self::Wlr(manager, device) => {
                let source = manager.create_data_source(queue, data.clone());
                for (mime, _) in data.iter() {
                    source.offer(mime.clone());
                }
                source.offer(own_mime.into());
                device.set_selection(Some(&source));
            }
        }
    }
}

pub(super) fn connect(monitoring: bool) -> Clipboard {
    let unavailable = || Clipboard {
        state: None,
        watch: None,
    };
    let Some((connection, globals, mut queue)) =
        Connection::connect_to_env().ok().and_then(|conn| {
            let (globals, queue) = registry_queue_init::<State>(&conn).ok()?;
            Some((conn, globals, queue))
        })
    else {
        return unavailable();
    };
    let handle = queue.handle();
    let Ok(seat) = globals.bind::<WlSeat, _, _>(&handle, 1..=7, ()) else {
        return unavailable();
    };
    let backend = if let Ok(manager) = globals.bind::<ext::Manager, _, _>(&handle, 1..=1, ()) {
        let device = manager.get_data_device(&seat, &handle, ());
        Backend::Ext(manager, device)
    } else if let Ok(manager) = globals.bind::<wlr::Manager, _, _>(&handle, 1..=2, ()) {
        let device = manager.get_data_device(&seat, &handle, ());
        Backend::Wlr(manager, device)
    } else {
        return unavailable();
    };

    let state = Rc::new(RefCell::new(State {
        connection: connection.clone(),
        queue: handle,
        backend: Some(backend),
        controls: Controls::default(),
        own_mime: format!("application/x-labwc-panel-clipboard-{}", std::process::id()),
        weak: Weak::new(),
        reading: None,
        saved: Vec::new(),
        enabled: true,
        monitoring,
        missing: false,
        owned: false,
    }));
    state.borrow_mut().weak = Rc::downgrade(&state);
    state.borrow().refresh();
    if queue.roundtrip(&mut state.borrow_mut()).is_err() {
        state.borrow_mut().disconnected();
        return unavailable();
    }

    let weak = Rc::downgrade(&state);
    let watch = glib::source::unix_fd_add_local(
        connection.as_fd().as_raw_fd(),
        glib::IOCondition::IN | glib::IOCondition::HUP | glib::IOCondition::ERR,
        move |_, flags| {
            let Some(state) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let closed = flags.intersects(glib::IOCondition::HUP | glib::IOCondition::ERR);
            let read_failed = !closed && queue.prepare_read().is_some_and(|guard| {
                guard.read().is_err_and(|error| {
                    !matches!(error, wayland_client::backend::WaylandError::Io(e) if e.kind() == std::io::ErrorKind::WouldBlock)
                })
            });
            if closed || read_failed || queue.dispatch_pending(&mut state.borrow_mut()).is_err() {
                state.borrow_mut().disconnected();
                return glib::ControlFlow::Break;
            }
            let _ = connection.flush();
            glib::ControlFlow::Continue
        },
    );
    Clipboard {
        state: Some(state),
        watch: Some(watch),
    }
}

delegate_noop!(State: ignore WlSeat);

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wayland_client::protocol::wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

macro_rules! implement_dispatch {
    () => {
        use super::*;
        use wayland_client::Proxy;

        delegate_noop!(State: ignore Manager);

        impl Dispatch<Device, ()> for State {
            event_created_child!(State, Device, [
                device::EVT_DATA_OFFER_OPCODE => (Offer, OfferData::default())
            ]);

            fn event(
                state: &mut Self,
                device: &Device,
                event: device::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                match event {
                    device::Event::Selection { id: Some(offer) } => {
                        if let Some(data) = offer.data::<OfferData>() {
                            let formats = data.lock().expect("clipboard MIME list");
                            state.selected(&formats, |mime, fd| offer.receive(mime, fd.as_fd()));
                        }
                        offer.destroy();
                    }
                    device::Event::Selection { id: None } => state.lost(),
                    device::Event::PrimarySelection { id: Some(offer) } => offer.destroy(),
                    device::Event::Finished => {
                        device.destroy();
                        state.disconnected();
                    }
                    _ => {}
                }
            }
        }

        impl Dispatch<Offer, OfferData> for State {
            fn event(
                state: &mut Self,
                _: &Offer,
                event: offer::Event,
                data: &OfferData,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let offer::Event::Offer { mime_type } = event
                    && (mime_type == state.own_mime
                        || super::super::skip_mime(&mime_type)
                        || super::super::FORMATS
                            .iter()
                            .flat_map(|formats| formats.iter())
                            .any(|allowed| mime_type.eq_ignore_ascii_case(allowed)))
                {
                    let mut formats = data.lock().expect("clipboard MIME list");
                    if !formats.iter().any(|mime| mime.eq_ignore_ascii_case(&mime_type)) {
                        formats.push(mime_type);
                    }
                }
            }
        }

        impl Dispatch<Source, SourceData> for State {
            fn event(
                _: &mut Self,
                source: &Source,
                event: source::Event,
                data: &SourceData,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                match event {
                    source::Event::Send { mime_type, fd } => {
                        if let Some((_, bytes)) = data.iter().find(|(mime, _)| *mime == mime_type) {
                            send(fd, bytes.clone());
                        }
                    }
                    source::Event::Cancelled => source.destroy(),
                    _ => {}
                }
            }
        }
    };
}

mod ext {
    pub(super) use wayland_protocols::ext::data_control::v1::client::{
        ext_data_control_device_v1::{self as device, ExtDataControlDeviceV1 as Device},
        ext_data_control_manager_v1::ExtDataControlManagerV1 as Manager,
        ext_data_control_offer_v1::{self as offer, ExtDataControlOfferV1 as Offer},
        ext_data_control_source_v1::{self as source, ExtDataControlSourceV1 as Source},
    };
    implement_dispatch!();
}

mod wlr {
    pub(super) use wayland_protocols_wlr::data_control::v1::client::{
        zwlr_data_control_device_v1::{self as device, ZwlrDataControlDeviceV1 as Device},
        zwlr_data_control_manager_v1::ZwlrDataControlManagerV1 as Manager,
        zwlr_data_control_offer_v1::{self as offer, ZwlrDataControlOfferV1 as Offer},
        zwlr_data_control_source_v1::{self as source, ZwlrDataControlSourceV1 as Source},
    };
    implement_dispatch!();
}
