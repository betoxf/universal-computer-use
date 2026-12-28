use std::collections::HashMap;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::path::Path;

use agent_desktop_core::Deadline;

use crate::system::display::wayland_registry::{self, HoldsRegistry, Link, RegistryRecord};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use wayland_client::backend::ObjectId;
use wayland_client::protocol::wl_callback::{self, WlCallback};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, event_created_child};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_device_v1::{
    self, ExtDataControlDeviceV1,
};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_manager_v1::ExtDataControlManagerV1;
use wayland_protocols::ext::data_control::v1::client::ext_data_control_offer_v1::{
    self, ExtDataControlOfferV1,
};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_source_v1::{
    self, ExtDataControlSourceV1,
};

pub(crate) const MANAGER_INTERFACE: &str = "ext_data_control_manager_v1";
pub(crate) const OWNER_MARKER_PREFIX: &str = "application/x-agent-desktop-owner-";
const SEAT_INTERFACE: &str = "wl_seat";
const SEAT_VERSION: u32 = 1;
const MANAGER_VERSION: u32 = 1;
const MAX_PENDING_OFFERS: usize = 16;
const MAX_OFFER_MIMES: usize = 256;
const MAX_MIME_BYTES: usize = 256;

#[derive(Default)]
pub(crate) struct State {
    record: RegistryRecord,
    offers: HashMap<ObjectId, Vec<String>>,
    selection: Option<ExtDataControlOfferV1>,
    ignore_offers: bool,
    pub(crate) cancelled: bool,
    pub(crate) sends: Vec<(String, OwnedFd)>,
}

/// Whether one more offer may be tracked: a reader keeps at most
/// `MAX_PENDING_OFFERS`, and an owner that sets its own selection keeps none.
pub(crate) fn admits_offer(ignore_offers: bool, pending: usize) -> bool {
    !ignore_offers && pending < MAX_PENDING_OFFERS
}

/// Whether an offer may record `mime_type`: bounded count and bounded length.
pub(crate) fn admits_mime(mimes: usize, mime_type: &str) -> bool {
    mimes < MAX_OFFER_MIMES && mime_type.len() <= MAX_MIME_BYTES
}

impl State {
    fn replace_selection(&mut self, id: Option<ExtDataControlOfferV1>) {
        if let Some(previous) = self.selection.take() {
            self.offers.remove(&previous.id());
            previous.destroy();
        }
        match &id {
            Some(offer) => {
                let active = offer.id();
                self.offers.retain(|key, _| key == &active);
            }
            None => self.offers.clear(),
        }
        self.selection = id;
    }

    /// Drops every tracked offer and the selection an owner was reading, so the
    /// next offer the compositor sends is destroyed instead of retained.
    pub(crate) fn ignore_offers(&mut self) {
        self.ignore_offers = true;
        self.offers.clear();
        if let Some(previous) = self.selection.take() {
            previous.destroy();
        }
    }
}

pub(crate) struct Session {
    link: Link<State>,
    pub(crate) state: State,
    manager: ExtDataControlManagerV1,
    device: ExtDataControlDeviceV1,
}

impl Dispatch<WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        _: &WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            state.record.apply(wl_registry::Event::Global {
                name,
                interface,
                version,
            });
        }
    }
}

impl Dispatch<WlCallback, ()> for State {
    fn event(
        state: &mut Self,
        _: &WlCallback,
        event: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.record.finish_sync(event);
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlSeat,
        _: <WlSeat as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtDataControlManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ExtDataControlManagerV1,
        _: <ExtDataControlManagerV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtDataControlDeviceV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ExtDataControlDeviceV1,
        event: ext_data_control_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_data_control_device_v1::Event::DataOffer { id } => {
                if admits_offer(state.ignore_offers, state.offers.len()) {
                    state.offers.insert(id.id(), Vec::new());
                } else {
                    id.destroy();
                }
            }
            ext_data_control_device_v1::Event::Selection { id } => {
                if !state.ignore_offers {
                    state.replace_selection(id);
                } else if let Some(offer) = id {
                    offer.destroy();
                }
            }
            ext_data_control_device_v1::Event::PrimarySelection { id: Some(offer) } => {
                state.offers.remove(&offer.id());
                offer.destroy();
            }
            _ => {}
        }
    }

    event_created_child!(State, ExtDataControlDeviceV1, [
        ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ExtDataControlOfferV1, ()),
    ]);
}

impl Dispatch<ExtDataControlOfferV1, ()> for State {
    fn event(
        state: &mut Self,
        offer: &ExtDataControlOfferV1,
        event: ext_data_control_offer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_data_control_offer_v1::Event::Offer { mime_type } = event
            && let Some(formats) = state.offers.get_mut(&offer.id())
            && admits_mime(formats.len(), &mime_type)
        {
            formats.push(mime_type);
        }
    }
}

impl Dispatch<ExtDataControlSourceV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ExtDataControlSourceV1,
        event: ext_data_control_source_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_data_control_source_v1::Event::Send { mime_type, fd } => {
                state.sends.push((mime_type, fd));
            }
            ext_data_control_source_v1::Event::Cancelled => state.cancelled = true,
            _ => {}
        }
    }
}

pub(crate) fn wait_for(fd: BorrowedFd<'_>, flags: PollFlags, deadline: Deadline) -> bool {
    loop {
        if deadline.is_expired() {
            return false;
        }
        let remaining = deadline.remaining();
        let timeout = Timespec {
            tv_sec: i64::try_from(remaining.as_secs()).unwrap_or(i64::MAX),
            tv_nsec: i64::from(remaining.subsec_nanos()),
        };
        match poll(&mut [PollFd::new(&fd, flags)], Some(&timeout)) {
            Ok(0) => return false,
            Ok(_) => return true,
            Err(Errno::INTR) => {}
            Err(_) => return false,
        }
    }
}

impl Session {
    /// Connects to the compositor socket and binds the data-control manager
    /// and the first seat. `None` is a compositor that does not advertise
    /// `ext_data_control_manager_v1`, or one that answers nothing.
    pub(crate) fn connect(path: &Path, deadline: Deadline) -> Option<Self> {
        let mut link = wayland_registry::open::<State>(path, deadline).ok()??;
        let mut state = State::default();
        if !link.roundtrip(&mut state, deadline).ok()? {
            return None;
        }
        let qh = link.handle();
        let (manager_global, manager_version) =
            *state.record.advertised(MANAGER_INTERFACE).first()?;
        let (seat_global, seat_version) = *state.record.advertised(SEAT_INTERFACE).first()?;
        let manager: ExtDataControlManagerV1 = link.registry().bind(
            manager_global,
            manager_version.min(MANAGER_VERSION),
            &qh,
            (),
        );
        let seat: WlSeat =
            link.registry()
                .bind(seat_global, seat_version.min(SEAT_VERSION), &qh, ());
        let device = manager.get_data_device(&seat, &qh, ());
        let mut session = Self {
            link,
            state,
            manager,
            device,
        };
        session.settle(deadline)?;
        Some(session)
    }

    pub(crate) fn settle(&mut self, deadline: Deadline) -> Option<()> {
        self.link
            .roundtrip(&mut self.state, deadline)
            .ok()?
            .then_some(())
    }

    pub(crate) fn drain(&mut self) -> bool {
        self.link.drain(&mut self.state) && self.link.flush().is_ok()
    }

    pub(crate) fn connection_fd(&self) -> BorrowedFd<'_> {
        self.link.connection_fd()
    }

    pub(crate) fn ignore_offers(&mut self) {
        self.state.ignore_offers();
    }

    pub(crate) fn create_source(&self) -> ExtDataControlSourceV1 {
        self.manager.create_data_source(&self.link.handle(), ())
    }

    pub(crate) fn set_selection(&self, source: Option<&ExtDataControlSourceV1>) {
        self.device.set_selection(source);
    }

    pub(crate) fn held_formats(&self) -> Option<Vec<String>> {
        let offer = self.state.selection.as_ref()?;
        self.state.offers.get(&offer.id()).cloned()
    }

    pub(crate) fn request(&mut self, mime: &str, write: BorrowedFd<'_>) -> Option<()> {
        self.state
            .selection
            .as_ref()?
            .receive(mime.to_owned(), write);
        self.settle(Deadline::after(2_000).ok()?)
    }
}

impl HoldsRegistry for State {
    fn record(&mut self) -> &mut RegistryRecord {
        &mut self.record
    }
}

/// The window-like identity of an owner: a hash of the nonce it was started with.
pub(crate) fn window_of(nonce: &str) -> u32 {
    nonce.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

pub(crate) fn marker_for(nonce: &str) -> String {
    format!("{OWNER_MARKER_PREFIX}{nonce}")
}

/// The identity of the owner that offered `formats`, read from its marker format.
pub(crate) fn marker_window(formats: &[String]) -> Option<u32> {
    formats
        .iter()
        .find_map(|name| name.strip_prefix(OWNER_MARKER_PREFIX))
        .map(window_of)
}

#[cfg(test)]
#[path = "data_control_tests.rs"]
mod tests;
