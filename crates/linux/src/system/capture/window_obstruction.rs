use crate::system::x11::X11Read;
use crate::system::x11::protocol::DesktopPlacement;
use crate::system::x11::stacking::decode::frame_rectangle;
use crate::system::x11::stacking::types::StackedWindow;
use crate::system::x11::stacking::types::StackingSnapshot;
use crate::tree::Extents;

/// Whether anything paints over a rectangle. `Unknown` is the absence of an
/// answer and is never read as `Clear`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cover {
    Clear,
    Covered,
    Unknown,
}

fn overlaps(left: Extents, right: Extents) -> bool {
    left.x < right.x.saturating_add(right.width)
        && right.x < left.x.saturating_add(left.width)
        && left.y < right.y.saturating_add(right.height)
        && right.y < left.y.saturating_add(left.height)
}

/// Whether a managed window is painted now: mapped, not minimised and on the
/// current desktop or every desktop. `None` when its desktop is unknown.
fn is_shown(window: &StackedWindow, snapshot: &StackingSnapshot) -> Option<bool> {
    if window.flags.hidden || !window.flags.mapped {
        return Some(false);
    }
    match (window.desktop, snapshot.current_desktop) {
        (DesktopPlacement::Sticky, _) => Some(true),
        (DesktopPlacement::On(desktop), Some(current)) => Some(desktop == current),
        (DesktopPlacement::On(_), None) => Some(true),
        (DesktopPlacement::Unknown, _) => None,
    }
}

fn above_target(snapshot: &StackingSnapshot, target_client: u32) -> Option<&[StackedWindow]> {
    let position = snapshot
        .stack
        .iter()
        .position(|window| window.id == target_client)?;
    Some(&snapshot.stack[position + 1..])
}

/// Decides from the stacking snapshot whether any window above the target
/// overlaps `rect` by at least one pixel. A managed window counts when it is
/// mapped, not minimised and on the current desktop or every desktop; a mapped
/// override-redirect window above the target always counts. A window above
/// whose desktop is unknown, or a target the snapshot does not list, leaves the
/// answer unknown unless another window already covers.
pub(crate) fn cover(read: &X11Read<StackingSnapshot>, target_client: u32, rect: Extents) -> Cover {
    let X11Read::Ready(snapshot) = read else {
        return Cover::Unknown;
    };
    let Some(above) = above_target(snapshot, target_client) else {
        return Cover::Unknown;
    };
    if snapshot
        .override_redirect_above
        .iter()
        .any(|window| overlaps(*window, rect))
    {
        return Cover::Covered;
    }
    let mut unknown = false;
    for window in above {
        if !overlaps(frame_rectangle(window.client, Some(window.extents)), rect) {
            continue;
        }
        match is_shown(window, snapshot) {
            Some(true) => return Cover::Covered,
            None => unknown = true,
            Some(false) => {}
        }
    }
    if unknown {
        Cover::Unknown
    } else {
        Cover::Clear
    }
}

#[cfg(test)]
#[path = "window_obstruction_tests.rs"]
mod tests;
