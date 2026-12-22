use agent_desktop_core::Deadline;

use super::owner::owner_record::{Handshake, OwnerRecord};
use super::payload::Payload;
use super::x11_read::fresh_deadline;
use super::x11_requestor::SelectionServer;

/// How far a set has proved that its owner holds the selection. A claim
/// starts as attempted and advances only on what a fresh connection sees:
/// the owner record, then the offered formats, then the served bytes. Any
/// other sight ends it as unknown, and an unknown claim is never success.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Claim {
    Attempted,
    Owner(OwnerRecord),
    FormatsObserved(OwnerRecord),
    BytesObserved,
    Unknown,
}

impl Claim {
    pub(crate) fn recorded(self, handshake: &Handshake) -> Self {
        match (self, handshake) {
            (Self::Attempted, Handshake::Ready(record)) => Self::Owner(record.clone()),
            _ => Self::Unknown,
        }
    }

    pub(crate) fn observe_formats(
        self,
        server: &dyn SelectionServer,
        display: &str,
        payload: &Payload,
        deadline: Deadline,
    ) -> Self {
        let Self::Owner(record) = self else {
            return self;
        };
        let grace = fresh_deadline(deadline);
        let holds =
            matches!(server.owner(display, grace), Ok(Some(window)) if window == record.window);
        let offers_all = server.targets(display, grace).is_ok_and(|offered| {
            payload
                .targets
                .iter()
                .all(|target| offered.contains(&target.name))
        });
        if holds && offers_all {
            Self::FormatsObserved(record)
        } else {
            Self::Unknown
        }
    }

    pub(crate) fn observe_bytes(
        self,
        server: &dyn SelectionServer,
        display: &str,
        payload: &Payload,
        deadline: Deadline,
    ) -> Self {
        let Self::FormatsObserved(record) = self else {
            return self;
        };
        let Some(main) = payload.targets.first() else {
            return Self::Unknown;
        };
        let grace = fresh_deadline(deadline);
        let served = server.bytes(display, &main.name, grace);
        let still_holds =
            matches!(server.owner(display, grace), Ok(Some(window)) if window == record.window);
        match served {
            Ok(Some(bytes)) if bytes == main.bytes && still_holds => Self::BytesObserved,
            _ => Self::Unknown,
        }
    }
}

#[cfg(test)]
#[path = "claim_tests.rs"]
mod tests;
