use crate::system::x11::protocol::DesktopPlacement;
use crate::system::x11::protocol::WindowKind;
use crate::system::x11::stacking::decode::frame_rectangle;
use crate::system::x11::stacking::types::StackingSnapshot;
use crate::system::x11::stacking::types::{Layer, StackedWindow};
use crate::tree::Extents;
use crate::tree::placement::extents::admits;

/// What the stacking order says about a point of the target's window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Occlusion {
    /// A window above the target that takes the pointer at the point: a
    /// managed window whose frame contains it, or an override-redirect window
    /// whose input region does.
    CoveredBy {
        window: u32,
        frame: Extents,
    },
    Clear,
    /// A mapped override-redirect window above the target contains the point,
    /// but its input region was not read or does not hold it: nothing proves
    /// it takes the event.
    OverrideRedirectOver,
    Unknown,
}

/// The border drawn around a client, so the rectangle tested is the frame and
/// not the client: a title bar covers a point the client rectangle does not.
fn on_screen_now(window: &StackedWindow, current: Option<u32>) -> Option<bool> {
    match (window.desktop, current) {
        (DesktopPlacement::Sticky, _) => Some(true),
        (DesktopPlacement::On(desktop), Some(current)) => Some(desktop == current),
        (DesktopPlacement::On(_) | DesktopPlacement::Unknown, _) => None,
    }
}

/// Whether anything above the target in `snapshot` covers `point`, a point in
/// root coordinates, read in the one order the display server picks input in:
/// from the top down, the first window that proves it takes the point is the
/// cover, and a window above it that might take the point but proves nothing
/// leaves the receiver unknown. Windows that are hidden, unmapped, on another
/// desktop or of the desktop type are not above anything the user sees. With
/// no order read, a managed cover and an override-redirect window that both
/// might hold the point cannot be told apart and the answer is unknown.
pub(crate) fn occlusion(snapshot: &StackingSnapshot, target: u32, point: (i32, i32)) -> Occlusion {
    let Some(position) = snapshot.stack.iter().position(|window| window.id == target) else {
        return Occlusion::Unknown;
    };
    let own = &snapshot.stack[position];
    if own.flags.hidden
        || !own.flags.mapped
        || on_screen_now(own, snapshot.current_desktop) != Some(true)
    {
        return Occlusion::Unknown;
    }
    if snapshot.layers.is_empty() {
        return unordered(snapshot, position, point);
    }
    let mut verdict = Occlusion::Clear;
    for layer in snapshot.layers.iter().rev() {
        let (receiver, doubt) = match layer {
            Layer::Managed(id) => {
                let Some(window) = snapshot.stack.iter().find(|window| window.id == *id) else {
                    continue;
                };
                managed_layer(snapshot, window, point)
            }
            Layer::OverrideRedirect { id, bounds } => override_layer(snapshot, *id, *bounds, point),
        };
        match (receiver, doubt, verdict) {
            (Some(cover), _, Occlusion::Clear) => return cover,
            (Some(_), _, doubtful) => return doubtful,
            (None, Some(doubt), Occlusion::Clear) => verdict = doubt,
            _ => {}
        }
    }
    verdict
}

fn managed_layer(
    snapshot: &StackingSnapshot,
    window: &StackedWindow,
    point: (i32, i32),
) -> (Option<Occlusion>, Option<Occlusion>) {
    if window.flags.hidden || !window.flags.mapped || window.kind == WindowKind::Desktop {
        return (None, None);
    }
    let frame = frame_rectangle(window.client, Some(window.extents));
    if !admits(frame, point) {
        return (None, None);
    }
    match on_screen_now(window, snapshot.current_desktop) {
        Some(true) => (
            Some(Occlusion::CoveredBy {
                window: window.id,
                frame,
            }),
            None,
        ),
        Some(false) => (None, None),
        None => (None, Some(Occlusion::Unknown)),
    }
}

fn override_layer(
    snapshot: &StackingSnapshot,
    id: u32,
    bounds: Extents,
    point: (i32, i32),
) -> (Option<Occlusion>, Option<Occlusion>) {
    if !admits(bounds, point) {
        return (None, None);
    }
    match snapshot
        .override_redirect_receiving
        .iter()
        .find(|(window, rect)| *window == id && admits(*rect, point))
    {
        Some((window, frame)) => (
            Some(Occlusion::CoveredBy {
                window: *window,
                frame: *frame,
            }),
            None,
        ),
        None => (None, Some(Occlusion::OverrideRedirectOver)),
    }
}

fn unordered(snapshot: &StackingSnapshot, position: usize, point: (i32, i32)) -> Occlusion {
    let managed = snapshot.stack[position + 1..]
        .iter()
        .rev()
        .map(|window| managed_layer(snapshot, window, point))
        .fold(
            (None, None),
            |found: (Option<Occlusion>, Option<Occlusion>), next| {
                (found.0.or(next.0), found.1.or(next.1))
            },
        );
    let overlay_holds = snapshot
        .override_redirect_above
        .iter()
        .any(|rect| admits(*rect, point));
    match (managed, overlay_holds) {
        ((Some(_), _), true) | ((None, Some(_)), true) => Occlusion::Unknown,
        ((Some(cover), _), false) => cover,
        ((None, Some(doubt)), false) => doubt,
        ((None, None), true) => snapshot
            .override_redirect_receiving
            .iter()
            .find(|(_, rect)| admits(*rect, point))
            .map_or(Occlusion::OverrideRedirectOver, |(window, frame)| {
                Occlusion::CoveredBy {
                    window: *window,
                    frame: *frame,
                }
            }),
        ((None, None), false) => Occlusion::Clear,
    }
}

#[cfg(test)]
#[path = "hit_occlusion_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "hit_occlusion_proof_tests.rs"]
mod proof_tests;

#[cfg(test)]
#[path = "hit_occlusion_seam_tests.rs"]
mod seam_tests;
