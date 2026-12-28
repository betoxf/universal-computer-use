//! A concrete world on a real X server for the physical legs that need no
//! accessibility bus: input goes through XTEST and the logger sees it.

use std::sync::Arc;

use agent_desktop_core::{InteractionLease, acquire_unix_interaction_lease};

use crate::input::physical::target_world::LiveWorld;
use crate::input::x11::seam_log_tests::{Logged, deadline};
use crate::system::SharedBus;

pub(crate) struct Xorg {
    pub(crate) logged: Logged,
    bus: SharedBus,
    lease: InteractionLease,
}

impl Xorg {
    pub(crate) fn start() -> Self {
        let lease = acquire_unix_interaction_lease(
            deadline(30_000),
            &crate::system::interaction::interaction_lease::lock_root()
                .expect("the interaction lock root resolves"),
        )
        .expect("the interaction lease");
        Self {
            logged: Logged::start(),
            bus: SharedBus::default(),
            lease,
        }
    }

    pub(crate) fn world(&self) -> LiveWorld<'_> {
        self.world_on(&self.bus)
    }

    /// The world of this X server with the accessibility bus `bus`, for a leg
    /// that reads an element from a scripted AT-SPI peer.
    pub(crate) fn world_on<'a>(&'a self, bus: &'a SharedBus) -> LiveWorld<'a> {
        LiveWorld::with_caps(bus, &self.lease, Arc::new(self.logged.seam.caps()))
    }
}
