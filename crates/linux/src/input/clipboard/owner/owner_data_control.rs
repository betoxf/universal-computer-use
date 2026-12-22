use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use agent_desktop_core::Deadline;
use wayland_protocols::ext::data_control::v1::client::ext_data_control_source_v1::ExtDataControlSourceV1;

use super::owner_sends::Sends;
use crate::input::clipboard::data_control::{Session, marker_for};
use crate::input::clipboard::payload::Payload;

const CONNECT_BUDGET_MS: u64 = 10_000;

struct Offer {
    name: String,
    bytes: Arc<[u8]>,
}

/// One claimed Wayland selection: the connection and source that own it and
/// the targets the owner serves.
pub(crate) struct DataOwner {
    session: Session,
    offers: Vec<Offer>,
    _source: ExtDataControlSourceV1,
}

pub(crate) fn is_wayland_key(display: &str) -> bool {
    display.starts_with('/')
}

/// Connects to the compositor socket `socket`, offers every target and sets
/// the selection, then waits for the compositor to settle it.
pub(crate) fn claim(socket: &str, payload: &Payload, nonce: &str) -> Result<DataOwner, String> {
    let deadline = Deadline::after(CONNECT_BUDGET_MS).map_err(|error| error.message)?;
    let mut session = Session::connect(Path::new(socket), deadline)
        .ok_or("the compositor does not offer ext-data-control")?;
    session.ignore_offers();
    let source = session.create_source();
    for target in &payload.targets {
        source.offer(target.name.clone());
    }
    source.offer(marker_for(nonce));
    session.set_selection(Some(&source));
    session
        .settle(deadline)
        .ok_or("the compositor did not settle the selection")?;
    if session.state.cancelled {
        return Err("the compositor refused the selection".to_owned());
    }
    Ok(DataOwner {
        session,
        offers: payload
            .targets
            .iter()
            .map(|target| Offer {
                name: target.name.clone(),
                bytes: Arc::from(target.bytes.as_slice()),
            })
            .collect(),
        _source: source,
    })
}

impl DataOwner {
    /// Serves requests until another client takes the selection or the
    /// connection ends. There is no timer: an owner that is never asked stays
    /// an owner.
    pub(crate) fn serve(&mut self) {
        let mut sends = Sends::default();
        loop {
            if !self.session.drain() || self.session.state.cancelled {
                return;
            }
            let now = Instant::now();
            for (mime, fd) in std::mem::take(&mut self.session.state.sends) {
                if let Some(bytes) = self.bytes_of(&mime) {
                    sends.admit(fd, bytes, now);
                }
            }
            sends.advance(now);
            if sends.wait(self.session.connection_fd()).is_err() {
                return;
            }
        }
    }

    fn bytes_of(&self, mime: &str) -> Option<Arc<[u8]>> {
        self.offers
            .iter()
            .find(|offer| offer.name == mime)
            .map(|offer| Arc::clone(&offer.bytes))
    }
}
