//! The ancestor climbs the walk's callers share: one parent step and the
//! nearest scrollable viewport above an element.

use crate::tree::automation::failure_of;
use crate::tree::element::UIAElement;
use crate::tree::properties::property_ids::TreeProperty;
use crate::tree::properties::read_one;
use crate::tree::walk::viewport_bounds::viewport_bounds;
use crate::tree::walk::walker::DEFAULT_MAX_RAW_DEPTH;
use agent_desktop_core::{Deadline, Rect};
use uiautomation::core::UITreeWalker;

/// The climb toward the root could not be completed with a confident
/// answer: either the operation budget ran out between two cross-process
/// walker calls, or a parent read failed with a fault other than
/// exhaustion. Code review found the two collapsing into the same "no
/// viewport" answer as reaching the true root, which a caller reads as
/// licence to treat a genuinely clipped target as unclipped - so both
/// causes share this one shape, distinct from `Ok(None)`.
#[derive(Debug)]
pub struct BudgetExpired;

/// One step toward the root.
///
/// Exhaustion is `Ok(None)` - the climb reached the top - while any other
/// fault is `Err`, so a caller can tell "there is no parent" from "the
/// parent could not be read" and refuse to decide on the second.
pub fn parent_step(walker: &UITreeWalker, node: &UIAElement) -> Result<Option<UIAElement>, ()> {
    match walker.get_parent(&node.0) {
        Ok(parent) => Ok(Some(UIAElement::from(parent))),
        Err(error) => {
            if failure_of(&error).is_exhaustion() {
                Ok(None)
            } else {
                Err(())
            }
        }
    }
}

/// The nearest ancestor that advertises a scrollable viewport.
///
/// Every step is a cross-process call, so the deadline is consulted once per
/// step and a truncated climb is `Err` rather than a confident "no
/// viewport" - which a caller would read as licence to skip the clipping
/// question entirely.
pub fn nearest_scroll_viewport(
    target: &UIAElement,
    walker: &UITreeWalker,
    deadline: Deadline,
) -> Result<Option<UIAElement>, BudgetExpired> {
    let mut current = target.clone();
    for _ in 0..DEFAULT_MAX_RAW_DEPTH as usize {
        if deadline.is_expired() {
            return Err(BudgetExpired);
        }
        let parent = match parent_step(walker, &current) {
            Ok(Some(parent)) => parent,
            Ok(None) => return Ok(None),
            Err(()) => return Err(BudgetExpired),
        };
        if read_one(&parent, TreeProperty::ScrollAvailable).flag() == Some(true) {
            return Ok(Some(parent));
        }
        current = parent;
    }
    Ok(None)
}

/// The nearest scroll viewport's rectangle, for a caller that climbs once
/// and reads once.
pub fn nearest_scroll_viewport_bounds(
    target: &UIAElement,
    walker: &UITreeWalker,
    deadline: Deadline,
) -> Result<Option<Rect>, BudgetExpired> {
    nearest_scroll_viewport(target, walker, deadline)?
        .as_ref()
        .map(viewport_bounds)
        .transpose()
        .map(Option::flatten)
        .map_err(|_| BudgetExpired)
}
