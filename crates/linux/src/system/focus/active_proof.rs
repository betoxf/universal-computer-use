//! The proof that a window owns the focus on a session that cannot activate
//! one: its frame reports `ACTIVE`, it is the session's only active frame, and
//! the compositor's own record names the toplevel titled like it.

use std::sync::Arc;

use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, ErrorCode, WindowInfo};
use serde_json::json;

use super::focus_txn::{FocusTxn, session_active_frames};
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::window::wayland_toplevels::activated_for;
use crate::system::{SharedBus, within};
use crate::tree::AtspiElement;
use crate::tree::properties::node_read::read_name;

/// What the reads of one proof together said.
pub(crate) enum ActiveProofVerdict {
    Proven,
    FrameNotActive,
    NotTheOnlyActive,
    CompositorDisagrees,
}

impl ActiveProofVerdict {
    /// The refusal of an unproven target, before anything is sent.
    pub(crate) fn refusal(self) -> Result<(), AdapterError> {
        match self {
            Self::Proven => Ok(()),
            Self::FrameNotActive => Err(unproven("not_active")),
            Self::NotTheOnlyActive => Err(unproven("not_the_only_active_frame")),
            Self::CompositorDisagrees => Err(unproven("compositor_disagrees")),
        }
    }
}

fn unproven(cause: &'static str) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        "The target window could not be confirmed as the active window, so no input was sent",
    )
    .with_suggestion(format!(
        "Bring the target window to the front yourself, then retry. {}",
        agent_desktop_core::headed_mode_suggestion(
            "sends keys only to the window the compositor reports focused"
        )
    ))
    .with_details(json!({
        "check": "window_active",
        "cause": cause,
        "physical_delivery_started": false,
    }))
    .with_disposition(DeliverySemantics::not_delivered())
}

/// The verdict over the reads, refusing at the first one that cannot hold, so
/// the compositor is asked only once the frames leave the target possible.
pub(crate) fn verdict(
    active: Option<bool>,
    own: (&str, &str),
    active_frames: Option<&[(String, String)]>,
    compositor_agrees: impl FnOnce() -> bool,
) -> ActiveProofVerdict {
    if active != Some(true) {
        return ActiveProofVerdict::FrameNotActive;
    }
    match active_frames {
        Some([only]) if only.0 == own.0 && only.1 == own.1 => {}
        _ => return ActiveProofVerdict::NotTheOnlyActive,
    }
    if compositor_agrees() {
        return ActiveProofVerdict::Proven;
    }
    ActiveProofVerdict::CompositorDisagrees
}

/// The proof for a listed window: its frame's state, the session's active
/// frames, and the compositor's activated toplevel titled like it.
pub(crate) fn prove_window(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    win: &WindowInfo,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    let txn = FocusTxn::new(bus, win, Arc::clone(caps), deadline)?;
    let frame = txn.frame().map_err(|_| unproven("unreadable"))?;
    let agrees = || activated_for(txn.caps(), &win.title, deadline);
    let own = txn.own_frame();
    verdict(frame.active, own, txn.active_frames().as_deref(), agrees).refusal()
}

/// The proof for the frame an element lives in, over the same three reads.
pub(crate) fn prove_frame(
    bus: &SharedBus,
    caps: &SessionCapabilities,
    frame: &AtspiElement,
    active: Option<bool>,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    let active_frames = session_active_frames(bus, frame.pid(), deadline);
    let agrees = || {
        frame_title(bus, frame, deadline).is_some_and(|title| activated_for(caps, &title, deadline))
    };
    let own = (frame.bus_name(), frame.path());
    verdict(active, own, active_frames.as_deref(), agrees).refusal()
}

fn frame_title(bus: &SharedBus, frame: &AtspiElement, deadline: Deadline) -> Option<String> {
    let shared = bus.get(deadline).ok()?;
    let read = within(deadline, async {
        Ok(read_name(shared.inner(), frame).await)
    });
    read.ok().flatten().flatten()
}
