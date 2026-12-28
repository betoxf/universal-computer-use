use std::time::{Duration, Instant};

use agent_desktop_core::{
    AdapterError, Deadline, ErrorCode, ObservationRequest, ObservationRoot, SnapshotSurface,
};

use super::window_gone;
use crate::tree::WalkedNode;
use crate::tree::properties::field::ReadPurpose;
use crate::tree::surfaces::nested_dialog::{
    find_surface as find_nested, is_incomplete_surface as is_incomplete,
};
use crate::tree::vocabulary::role_numbers::is_web_document;
use crate::tree::{AtspiElement, ObservedRead, Walk, WalkLimits};

/// Gap between two corroborating reads of a filling tree.
pub(crate) const POLL: Duration = Duration::from_millis(200);
const EQUAL_READS: usize = 3;
const BUDGET_PERCENT: u32 = 70;

/// Decides when a web tree has stopped growing. A tree is settled when three
/// consecutive reads count the same nodes and non-busy document evidence or
/// a requested depth cut establishes readiness; the wait spends at most a share
/// of the budget the observation started with.
#[derive(Debug, Clone)]
pub(crate) struct Readiness {
    budget: Duration,
    last: Option<usize>,
    equal: usize,
}

impl Readiness {
    /// `remaining` is what the request's deadline had left when the wait began.
    pub(crate) fn new(remaining: Duration) -> Self {
        Self {
            budget: remaining * BUDGET_PERCENT / 100,
            last: None,
            equal: 0,
        }
    }

    pub(crate) fn needs_payload(&self) -> bool {
        self.equal >= EQUAL_READS - 1
    }

    /// Takes a full walk's count, elapsed wait, and whether a web document or
    /// requested depth cut proves the tree is more than an unfilled shell.
    pub(crate) fn after_walk(&mut self, nodes: usize, waited: Duration, ready: bool) -> Step {
        self.equal = if !ready {
            0
        } else if self.last == Some(nodes) {
            self.equal + 1
        } else {
            1
        };
        self.last = Some(nodes);
        if self.equal >= EQUAL_READS && ready {
            Step::Settled
        } else if waited + POLL > self.budget {
            Step::GiveUp
        } else {
            Step::Wait(POLL)
        }
    }
}

/// Whether the requested logical depth cut any subtree of a complete walk.
/// An unfilled browser shell is read in full, so it never carries a cut.
pub(crate) fn has_depth_cut(root: &WalkedNode<ObservedRead>) -> bool {
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if node.child_count.is_some() {
            return true;
        }
        pending.extend(&node.children);
    }
    false
}

/// Whether the walked tree contains a web document, which marks a web
/// host regardless of how its process is named.
pub(crate) fn has_web_document(root: &WalkedNode<ObservedRead>) -> bool {
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if is_web_document(node.payload.node.traits.role.present().copied()) {
            return true;
        }
        pending.extend(&node.children);
    }
    false
}

/// A full document or a requested depth cut is ready only when every visited
/// role answered and no document is busy or has an unread state set.
pub(crate) fn ready(root: &WalkedNode<ObservedRead>) -> bool {
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        let Some(role) = node.payload.node.traits.role.present() else {
            return false;
        };
        if is_web_document(Some(*role)) {
            let Some(states) = node.payload.node.traits.states.present() else {
                return false;
            };
            if crate::tree::vocabulary::states::StateBits::new(states)
                .has(crate::tree::vocabulary::states::BUSY)
            {
                return false;
            }
        }
        pending.extend(&node.children);
    }
    has_web_document(root) || has_depth_cut(root)
}

/// What to do after a walk of a tree that may still be filling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Settled,
    Wait(Duration),
    GiveUp,
}

fn dialog_absent(surface: SnapshotSurface) -> AdapterError {
    AdapterError::new(
        ErrorCode::ElementNotFound,
        format!("The window does not present a {} surface", surface.as_str()),
    )
    .with_suggestion("Open a dialog of the requested kind, or snapshot the window surface")
}

pub(super) type Walker<'a> = dyn FnMut(
        &AtspiElement,
        &WalkLimits,
        Deadline,
        ReadPurpose,
    ) -> Result<Walk<ObservedRead>, AdapterError>
    + 'a;

/// Walks until the tree has stopped growing when the window of a web engine
/// is observed, otherwise once. A read that only resolves a saved ref is
/// never waited for: the ref was captured from a settled tree, and one
/// complete read of the live window is what it is judged by. The second value
/// is false when the wait ended on its budget with the tree still changing.
/// A later read that fails because the budget ran
/// out returns the walk before it; any other failure is the failure of the
/// observation.
pub(super) fn settled_walk(
    root: &ObservationRoot<'_>,
    element: &AtspiElement,
    limits: &WalkLimits,
    request: &ObservationRequest,
    host: &mut SettleHost<'_>,
) -> Result<(Walk<ObservedRead>, bool), AdapterError> {
    let settles = !request.observation_mode.identity_only;
    let web_process =
        settles && matches!(root, ObservationRoot::Window(_)) && (host.is_web_process)(element)?;
    let mut tracker: Option<(Readiness, Instant)> = None;
    let mut previous: Option<Walk<ObservedRead>> = None;
    let mut sampling_deadline = request.deadline;
    let full = full_read(request);
    loop {
        let purpose = if full == ReadPurpose::Snapshot
            && tracker
                .as_ref()
                .is_some_and(|(readiness, _)| !readiness.needs_payload())
        {
            ReadPurpose::Sampling
        } else {
            full
        };
        let walk = match (host.walker)(element, limits, sampling_deadline, purpose) {
            Ok(walk) => walk,
            Err(error) if error.code == ErrorCode::Timeout && previous.is_some() => {
                return previous.map(|walk| (walk, false)).ok_or(error);
            }
            Err(error) => return Err(window_gone(root, error)),
        };
        if matches!(
            request.surface,
            SnapshotSurface::Sheet | SnapshotSurface::Alert
        ) && matches!(root, ObservationRoot::Window(_))
            && !crate::tree::surfaces::is_surface(&walk.root.payload.node, request.surface)
        {
            return nested_surface(element, walk, limits, request, host);
        }
        let waits = settles
            && matches!(root, ObservationRoot::Window(_))
            && (web_process || has_web_document(&walk.root));
        if !walk.complete || !waits {
            return Ok(if purpose == ReadPurpose::Sampling {
                (
                    previous.ok_or_else(|| request.deadline.timeout_error())?,
                    false,
                )
            } else {
                (walk, true)
            });
        }
        if tracker.is_none() {
            sampling_deadline = request
                .deadline
                .capped(request.deadline.remaining() * 80 / 100);
        }
        let (settle, since) = tracker
            .get_or_insert_with(|| (Readiness::new(request.deadline.remaining()), Instant::now()));
        match settle.after_walk(walk.node_count, since.elapsed(), ready(&walk.root)) {
            Step::Settled => return Ok((walk, true)),
            Step::GiveUp => {
                return Ok((
                    if purpose == ReadPurpose::Sampling {
                        previous.unwrap_or(walk)
                    } else {
                        walk
                    },
                    false,
                ));
            }
            Step::Wait(gap) => {
                (host.pause)(gap);
                if purpose == full {
                    previous = Some(walk);
                }
            }
        }
    }
}

/// The walk of a dialog drawn inside the window that was walked, rooted at
/// the dialog, or the absence of the requested surface. The refs resolve
/// against the dialog and not against the window. The request's depth limit
/// bounds the surface and not the search for it: a window that limit cut short
/// is walked again without it, because a dialog may sit below the cut.
fn nested_surface(
    window: &AtspiElement,
    mut window_walk: Walk<ObservedRead>,
    limits: &WalkLimits,
    request: &ObservationRequest,
    host: &mut SettleHost<'_>,
) -> Result<(Walk<ObservedRead>, bool), AdapterError> {
    if window_walk.complete && is_incomplete(&window_walk.root, request.surface) {
        let whole = WalkLimits::default();
        let uncut = WalkLimits {
            max_raw_depth: whole.max_raw_depth,
            max_logical_depth: whole.max_logical_depth,
            ..*limits
        };
        window_walk = (host.walker)(window, &uncut, request.deadline, full_read(request))?;
    }
    if !window_walk.complete || is_incomplete(&window_walk.root, request.surface) {
        return Err(AdapterError::timeout(
            "Dialog discovery did not read the complete window",
        ));
    }
    let dialogs = find_nested(&window_walk.root, request.surface);
    let dialog = match dialogs.as_slice() {
        [dialog] => dialog.element.clone(),
        [] => return Err(dialog_absent(request.surface)),
        _ => {
            return Err(AdapterError::new(
                ErrorCode::AmbiguousTarget,
                format!(
                    "The window presents multiple {} surfaces",
                    request.surface.as_str()
                ),
            )
            .with_suggestion("Snapshot the window and select a dialog by ref"));
        }
    };
    let walk = (host.walker)(&dialog, limits, request.deadline, full_read(request))?;
    Ok((walk, true))
}

/// The walk's own read: identity evidence alone when the request only
/// resolves a saved ref, the fields a query needs when it records no rectangle,
/// the full snapshot read otherwise.
fn full_read(request: &ObservationRequest) -> ReadPurpose {
    if request.observation_mode.identity_only {
        return ReadPurpose::Count;
    }
    if needs_geometry(request) {
        ReadPurpose::Snapshot
    } else {
        ReadPurpose::Query
    }
}

/// Whether this walk records a rectangle or evaluates states derived from
/// geometry (such as `offscreen` clipping). A stateless query that publishes no
/// ref reads no extents.
fn needs_geometry(request: &ObservationRequest) -> bool {
    let root = request.evidence_for_raw_depth(0);
    let descendants = request.descendant_evidence();
    root.ref_evidence.bounds || descendants.ref_evidence.bounds || root.states || descendants.states
}

/// What the settle loop needs from outside the tree: the walk itself, whether
/// a process is a web engine or has stopped, and how to wait.
pub(super) struct SettleHost<'a> {
    pub(super) walker: &'a mut Walker<'a>,
    pub(super) guid: &'a str,
    pub(super) is_web_process: &'a dyn Fn(&AtspiElement) -> Result<bool, AdapterError>,
    pub(super) reports_view_ids: &'a dyn Fn(&AtspiElement) -> bool,
    pub(super) stopped: &'a dyn Fn(u32) -> bool,
    pub(super) pause: &'a mut dyn FnMut(Duration),
    pub(super) place: &'a mut dyn FnMut(&mut Walk<ObservedRead>) -> Result<(), AdapterError>,
}

#[cfg(test)]
#[path = "readiness_tests.rs"]
mod tests;
