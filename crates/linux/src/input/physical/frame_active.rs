use std::time::Duration;

use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, ErrorCode};
use serde_json::json;

use crate::input::deliver::ensure_budget;
use crate::input::physical::target_world::LiveWorld;

use crate::system::ACCESSIBLE_INTERFACE;
use crate::system::display::session_route::Route;
use crate::system::focus::active_proof;
use crate::system::{SharedBus, within};
use crate::tree::AtspiElement;
use crate::tree::call;
use crate::tree::properties::absence::Liveness;
use crate::tree::properties::absence::gone_error;
use crate::tree::vocabulary::states::{ACTIVE, StateBits};

/// Reads the frame's own `ACTIVE` state. `None` means the state set could not
/// be read, which is not the same as the frame being inactive.
pub(crate) fn frame_active(
    bus: &SharedBus,
    frame: &AtspiElement,
    deadline: Deadline,
) -> Result<Option<bool>, AdapterError> {
    let shared = bus.get(deadline)?;
    within(deadline, async {
        let (role, states) = futures_util::future::join(
            call(shared.inner(), frame, ACCESSIBLE_INTERFACE, "GetRole", &()),
            call(shared.inner(), frame, ACCESSIBLE_INTERFACE, "GetState", &()),
        )
        .await;
        let role = role.and_then(|reply| reply.body().deserialize::<u32>());
        let liveness = Liveness::of(role.as_ref().err());
        for error in [role.as_ref().err(), states.as_ref().err()]
            .into_iter()
            .flatten()
        {
            if crate::system::is_connection_failure(error) {
                return Err(crate::system::classify(error));
            }
            if let Some(error) = gone_error(error, liveness) {
                return Err(error);
            }
        }
        if role.is_err() {
            return Ok(None);
        }
        Ok(states
            .ok()
            .and_then(|reply| reply.body().deserialize::<Vec<u32>>().ok())
            .map(|words| active_of(&words)))
    })
}

pub(crate) fn active_of(states: &[u32]) -> bool {
    StateBits::new(states).has(ACTIVE)
}

const ACTIVE_BUDGET: Duration = Duration::from_millis(1500);
const ACTIVE_POLL: Duration = Duration::from_millis(50);

/// What one read of the frame's state asks of the poll that made it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Poll {
    Settled,
    PauseThenRead,
    Spent,
}

pub(crate) fn poll_reads(budget: Duration) -> u128 {
    budget.as_millis() / ACTIVE_POLL.as_millis()
}

pub(crate) fn poll_after(read: Option<bool>, attempt: u128, reads: u128) -> Poll {
    if read == Some(true) {
        Poll::Settled
    } else if attempt < reads {
        Poll::PauseThenRead
    } else {
        Poll::Spent
    }
}

pub(crate) fn poll_active(
    world: &LiveWorld<'_>,
    element: &AtspiElement,
    budget: Duration,
    deadline: Deadline,
) -> Result<Option<bool>, AdapterError> {
    let reads = poll_reads(budget);
    let mut attempt = 0;
    loop {
        ensure_budget(deadline)?;
        let read = world.frame_active(element, deadline)?;
        match poll_after(read, attempt, reads) {
            Poll::Settled | Poll::Spent => return Ok(read),
            Poll::PauseThenRead => world.pause(ACTIVE_POLL),
        }
        attempt += 1;
    }
}

/// The focus gate of one keyboard delivery: the frame's own state and, on a
/// session that cannot activate a window, the compositor's record. It holds no
/// state: whether a refusal is worth more than "nothing was sent" belongs to
/// the delivery that has a count, not to how often the gate was asked.
pub(crate) struct ActiveGate<'a> {
    world: &'a LiveWorld<'a>,
    element: &'a AtspiElement,
    route: &'a Route,
    deadline: Deadline,
}

impl<'a> ActiveGate<'a> {
    pub(crate) fn new(
        world: &'a LiveWorld<'a>,
        element: &'a AtspiElement,
        route: &'a Route,
        deadline: Deadline,
    ) -> Self {
        Self {
            world,
            element,
            route,
            deadline,
        }
    }

    /// The preflight, before the first key: waits for the frame to report
    /// itself active.
    pub(crate) fn settle(&self) -> Result<(), AdapterError> {
        self.verdict(ACTIVE_BUDGET)
    }

    /// One batch the delivery is about to send: reads once, so a window that
    /// lost the focus stops the delivery where it is.
    pub(crate) fn check(&self) -> Result<(), AdapterError> {
        self.verdict(Duration::ZERO)
    }

    fn verdict(&self, budget: Duration) -> Result<(), AdapterError> {
        let read = poll_active(self.world, self.element, budget, self.deadline)
            .map_err(|error| error.with_disposition(DeliverySemantics::not_delivered()))?;
        active_verdict(read, || self.compositor_proof(read))
    }

    /// The compositor's own record is the proof on a route that cannot activate
    /// a window; an X11 route has the display server's answer already.
    fn compositor_proof(&self, active: Option<bool>) -> Result<(), AdapterError> {
        if !needs_compositor_proof(self.route) {
            return Ok(());
        }
        let frame = self.element.frame().ok_or_else(|| window_inactive(None))?;
        active_proof::prove_frame(
            self.world.bus(),
            self.world.caps(),
            frame,
            active,
            self.deadline,
        )
    }
}

/// One focus check: the frame's own read, then the compositor's proof. A
/// refusal here never claims that nothing was sent, because this layer has no
/// count: a delivery that has emitted upgrades it, and one that has not already
/// reports it as not delivered.
pub(crate) fn active_verdict(
    read: Option<bool>,
    proof: impl FnOnce() -> Result<(), AdapterError>,
) -> Result<(), AdapterError> {
    match read {
        Some(true) => proof(),
        read => Err(window_inactive(read)),
    }
}

/// Whether this route needs the compositor's own record: an X11 route has the
/// display server's answer, and every other route belongs to a session that
/// cannot activate a window, where the frame's state is the target's word.
pub(crate) fn needs_compositor_proof(route: &Route) -> bool {
    !matches!(route, Route::X11(_))
}

pub(crate) fn window_inactive(read: Option<bool>) -> AdapterError {
    let cause = match read {
        Some(_) => "not_active",
        None => "unreadable",
    };
    AdapterError::new(
        ErrorCode::ActionFailed,
        "The target window could not be confirmed active, so no key was sent",
    )
    .with_suggestion(
        "A pending system dialog can hold the keyboard; dismiss it, or focus the window, then retry",
    )
    .with_details(json!({
        "check": "window_active",
        "cause": cause,
        "physical_delivery_started": false,
    }))
    .with_disposition(DeliverySemantics::not_delivered())
}

/// Whether the refusal came from the focus gate, whose wording names the window
/// that could not be confirmed rather than how the transport failed.
pub(crate) fn is_focus_gate(error: &AdapterError) -> bool {
    error
        .details
        .as_ref()
        .and_then(|details| details.get("check"))
        .and_then(serde_json::Value::as_str)
        == Some("window_active")
}

/// The wording of a gate refusal the delivery reached after it had already
/// emitted keys: the same cause, and no claim that nothing was sent.
pub(crate) fn focus_lost(mut error: AdapterError) -> AdapterError {
    error.message =
        "The target window could no longer be confirmed active while keys were being sent"
            .to_owned();
    error.suggestion = Some("Focus the window again, then retry the remaining input".to_owned());
    if let Some(details) = error.details.as_mut() {
        details["cause"] = json!("lost");
    }
    error
}

#[cfg(test)]
#[path = "frame_active_tests.rs"]
mod tests;
