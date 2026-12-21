//! The decisions of a live read over values: what a read of a node means,
//! which further reads it needs, and what its projections say. The bus reads
//! feed these; none of them reads.
use agent_desktop_core::{AdapterError, LiveElement, PointerObservation, Rect};

use super::live_project::{global_bounds, pointer_rect};
use crate::tree::ObservedRead;
use crate::tree::observe::node_evidence::NodeEvidence;
use crate::tree::placement::Placement;
use crate::tree::placement::visibility::placed_states;
use crate::tree::properties::absence::Liveness;
use crate::tree::resolve::resolve_errors::{
    object_gone, owner_unreachable, settle_gone, window_tied,
};

/// Whether a node that answered with an empty state needs its parent read to
/// tell a destroyed object from a node that has no state to report.
pub(crate) fn needs_parent_check(node: &NodeEvidence) -> bool {
    node.liveness == Liveness::Alive
        && node
            .read
            .node
            .traits
            .states
            .present()
            .is_some_and(|words| words.iter().all(|word| *word == 0))
}

/// What the answer of one node read means. `parent_lacks` is only asked of a
/// node that `needs_parent_check`. An application that left and a destroyed
/// object are a settled `STALE_REF`; a node that did not answer is a timeout.
pub(crate) fn judge_read(
    outcome: Result<NodeEvidence, AdapterError>,
    parent_lacks: bool,
    pid: u32,
) -> Result<NodeEvidence, AdapterError> {
    let outcome = outcome.and_then(|node| match node.liveness {
        Liveness::Alive if needs_parent_check(&node) && parent_lacks => Err(object_gone()),
        Liveness::Alive => Ok(node),
        Liveness::TimedOut => Err(AdapterError::timeout(
            "The accessible object did not answer in time",
        )),
        Liveness::ObjectGone => Err(object_gone()),
        Liveness::AppGone => Err(owner_unreachable(pid)),
    });
    outcome.map_err(|error| settle_gone(error, pid))
}

pub(crate) fn pointer_projection(
    node: &NodeEvidence,
    placed: &Placement,
    global: bool,
) -> Result<PointerObservation, AdapterError> {
    let bounds = bounds_projection(&node.read, placed, global);
    if bounds.is_none() && placed.tie.is_some() {
        return Err(window_tied());
    }
    let states = placed_states(&node.read, &node.evidence, placed)?.states;
    Ok(PointerObservation { bounds, states })
}

/// The bounds of a node: the global ones put in X pixels by the transform, or
/// the pointer rectangle of the window-relative ones.
pub(crate) fn bounds_projection(
    read: &ObservedRead,
    placed: &Placement,
    global: bool,
) -> Option<Rect> {
    if global {
        global_bounds(read, placed)
    } else {
        pointer_rect(read, placed)
    }
}

/// The identity token a menu target reports: the popup context read now and
/// the actual live object path, or the bare object path when no context was
/// found. A place, never the element's identity.
pub(crate) fn retain_menu_object(
    mut live: LiveElement,
    element: &crate::tree::AtspiElement,
    context: Option<crate::tree::menu::menu_context::MenuContext>,
) -> LiveElement {
    let object = context.map_or_else(
        || element.object_identity(),
        |context| context.encode(&element.object_identity()),
    );
    live.identity.identifiers = live.identity.identifiers.with_retained_object(object);
    live
}

#[cfg(test)]
#[path = "live_judge_tests.rs"]
mod tests;
