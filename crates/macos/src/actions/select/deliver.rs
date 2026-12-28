//! How one selection candidate is delivered: the selection write first, then the
//! press it falls back to. A press activates its target, so it runs only when the
//! write sent nothing, and only once the policy authorizes it.

use agent_desktop_core::{
    AdapterError, DeclaredEffect, DeliveryObservation, DeliveryOutcome, DeliverySemantics,
    ErrorCode, InteractionPolicy,
};

use crate::actions::background_effect::authorize_press_fallback;

/// Runs the mechanisms of one candidate until one delivers. The selection write
/// goes first, and only a write that delivered nothing, or one the element does
/// not offer, falls back to a press: any other failure is the answer itself, and
/// pressing would only hide it behind a different one.
pub(super) fn deliver_candidate(
    allow_selected_attribute: bool,
    mut select_attribute: impl FnMut() -> Result<DeliveryOutcome, AdapterError>,
    mut press: impl FnMut() -> Result<bool, AdapterError>,
) -> Result<DeliveryOutcome, AdapterError> {
    let selected_error = if allow_selected_attribute {
        match select_attribute() {
            Ok(DeliveryOutcome::NotDelivered) => None,
            Ok(outcome) => return Ok(outcome),
            Err(error) if recoverable_selection_write(&error) => Some(error),
            Err(error) => return Err(error),
        }
    } else {
        None
    };
    if press()? {
        return Ok(DeliveryOutcome::Delivered(DeliveryObservation::Unverified));
    }
    if let Some(error) = selected_error {
        return Err(error);
    }
    Err(AdapterError::new(
        ErrorCode::ActionNotSupported,
        "The matching selection item did not support AXSelected or AXPress",
    )
    .with_disposition(DeliverySemantics::not_delivered()))
}

/// The collection selection in order: the selection write, then the press it
/// falls back to once that press is authorized. The declared effect is read only
/// when a press is about to be sent.
pub(super) fn deliver_collection_candidate(
    policy: InteractionPolicy,
    select_write: impl FnMut() -> Result<DeliveryOutcome, AdapterError>,
    predict_effect: impl Fn() -> Option<DeclaredEffect>,
    mut press: impl FnMut() -> Result<bool, AdapterError>,
) -> Result<DeliveryOutcome, AdapterError> {
    deliver_candidate(true, select_write, || {
        authorize_press_fallback(policy, predict_effect())?;
        press()
    })
}

/// Whether a selection write that failed may still be selected by a press: only
/// the write the element does not offer is recoverable. A permission, stale or
/// unanswered write is the result the caller asked for.
fn recoverable_selection_write(error: &AdapterError) -> bool {
    error.code == ErrorCode::ActionNotSupported
        && error.disposition == DeliverySemantics::not_delivered()
}
