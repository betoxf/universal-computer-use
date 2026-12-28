use crate::tree::placement::extents::aimable;
use crate::tree::properties::toolkit_id::ToolkitId;
use crate::tree::properties::toolkit_trust::reports_global_position;
use crate::tree::surfaces::top_level::is_top_level;
use crate::tree::vocabulary::states::{SHOWING, StateBits};
use crate::tree::{Extents, RawNode};

use crate::system::x11::{FrameExtents, FrameFacts, X11Client};

fn frame_around(client: &X11Client) -> Option<Extents> {
    let bounds = client.bounds?;
    let top = client.extents.map_or(0, |extents| extents.top);
    let top = i32::try_from(top).unwrap_or(0);
    Some(Extents {
        x: bounds.x,
        y: bounds.y - top,
        width: bounds.width,
        height: bounds.height + top,
    })
}

fn without_shadow(client: &X11Client, frame: Extents) -> Extents {
    let (left, top, right, bottom) = client.shadow;
    Extents {
        x: frame.x + left,
        y: frame.y + top,
        width: frame.width - left - right,
        height: frame.height - top - bottom,
    }
}

fn sits_at(client: &X11Client, extents: Extents) -> bool {
    frame_around(client)
        .is_some_and(|frame| frame == extents || without_shadow(client, frame) == extents)
}

fn same_size(left: Extents, right: Extents) -> bool {
    left.width == right.width && left.height == right.height
}

fn unnamed_client(frame: &FrameFacts, clients: &[X11Client]) -> Vec<u32> {
    let Some(size) = frame.extents.filter(|size| aimable(*size)) else {
        return Vec::new();
    };
    let matching: Vec<u32> = clients
        .iter()
        .filter(|client| client.pid == Some(frame.pid))
        .filter(|client| {
            frame_around(client).is_some_and(|outer| {
                same_size(size, outer) || same_size(size, without_shadow(client, outer))
            })
        })
        .map(|client| client.id)
        .collect();
    match matching.as_slice() {
        [] => Vec::new(),
        [only] => vec![*only],
        _ => matching,
    }
}

/// The client of a window whose title no client carries: the toolkit's
/// accessible title can differ from the window manager's. Identity is the
/// process and the place: the one same-process client at the window's global
/// extents. A window with no accessible title, which names nothing a client
/// could contradict, also takes the only same-process client. Several
/// same-process clients that extents cannot tell apart stay a tie, never a
/// guess, and a titled window with no place never takes a client by process.
fn by_process(frame: &FrameFacts, clients: &[X11Client]) -> Vec<u32> {
    let same: Vec<&X11Client> = clients
        .iter()
        .filter(|client| client.pid == Some(frame.pid))
        .collect();
    if let (true, Some(extents)) = (frame.global_position, frame.extents) {
        let placed: Vec<&&X11Client> = same
            .iter()
            .filter(|client| sits_at(client, extents))
            .collect();
        if let [only] = placed.as_slice() {
            return vec![only.id];
        }
    }
    if !frame.title.is_empty() {
        return Vec::new();
    }
    match same.as_slice() {
        [] => Vec::new(),
        [only] => vec![only.id],
        _ => same.iter().map(|client| client.id).collect(),
    }
}

/// The client of a window, by process id and title first. A tie is broken by
/// the window's extents only when the toolkit reports them in screen
/// coordinates: the accessibility rectangle then equals the client rectangle
/// grown upward by the top frame extent. A tie that extents cannot break
/// stays a tie, and child order is never used. An unnamed frame with local
/// extents needs an exact, unique same-process size match, including the
/// toolkit's client-side shadow convention; a missing size identifies nothing.
pub(crate) fn match_client(frame: &FrameFacts, clients: &[X11Client]) -> Vec<u32> {
    if frame.title.is_empty() && !frame.global_position {
        return if frame.size_identity {
            unnamed_client(frame, clients)
        } else {
            Vec::new()
        };
    }
    let named: Vec<&X11Client> = clients
        .iter()
        .filter(|client| client.pid == Some(frame.pid) && client.title.matches(&frame.title))
        .collect();
    let [_, _, ..] = named.as_slice() else {
        return named
            .first()
            .map_or_else(|| by_process(frame, clients), |client| vec![client.id]);
    };
    if let (true, Some(extents)) = (frame.global_position, frame.extents) {
        let placed: Vec<&&X11Client> = named
            .iter()
            .filter(|client| sits_at(client, extents))
            .collect();
        if let [only] = placed.as_slice() {
            return vec![only.id];
        }
    }
    named.iter().map(|client| client.id).collect()
}

pub(crate) fn same_geometry(frame: &FrameFacts, client: &X11Client) -> bool {
    let (Some(actual), Some(native)) = (frame.extents, client.bounds) else {
        return false;
    };
    let edges = client.extents.unwrap_or(FrameExtents {
        left: 0,
        right: 0,
        top: 0,
        bottom: 0,
    });
    let Ok(left) = i32::try_from(edges.left) else {
        return false;
    };
    let Ok(right) = i32::try_from(edges.right) else {
        return false;
    };
    let Ok(top) = i32::try_from(edges.top) else {
        return false;
    };
    let Ok(bottom) = i32::try_from(edges.bottom) else {
        return false;
    };
    let outer = Extents {
        x: native.x.saturating_sub(left),
        y: native.y.saturating_sub(top),
        width: native.width.saturating_add(left).saturating_add(right),
        height: native.height.saturating_add(top).saturating_add(bottom),
    };
    [native, outer].iter().any(|bounds| {
        let (l, t, r, b) = client.shadow;
        let content = Extents {
            x: bounds.x.saturating_add(l),
            y: bounds.y.saturating_add(t),
            width: bounds.width.saturating_sub(l).saturating_sub(r),
            height: bounds.height.saturating_sub(t).saturating_sub(b),
        };
        [*bounds, content].iter().any(|expected| {
            actual.width > 0
                && actual.height > 0
                && actual.width == expected.width
                && actual.height == expected.height
                && (!frame.global_position || (actual.x == expected.x && actual.y == expected.y))
        })
    })
}

fn size(node: &RawNode) -> Option<(i32, i32)> {
    let bounds = node.extents.present()?;
    aimable(*bounds).then_some((bounds.width, bounds.height))
}

/// An unnamed showing top-level without global positions may identify an X11
/// client by size only when no other top-level could claim that size. An unread
/// window size leaves the association unknown.
pub(crate) fn permits_size_match(
    node: &RawNode,
    siblings: &[RawNode],
    toolkit: &ToolkitId,
    expected: Option<Extents>,
) -> bool {
    let eligible = !reports_global_position(toolkit)
        && is_top_level(&node.traits.interfaces)
        && node.properties.name.present().is_some_and(String::is_empty)
        && node.traits.states.present().is_some_and(|words| {
            let bits = StateBits::new(words);
            bits.has(SHOWING)
        });
    let Some(target) = size(node).filter(|_| eligible) else {
        return false;
    };
    if expected.map(|bounds| (bounds.width, bounds.height)) != Some(target) {
        return false;
    }
    let mut matching = 0;
    for sibling in siblings {
        if sibling.traits.interfaces.is_unread() || sibling.traits.states.is_unread() {
            return false;
        }
        if is_top_level(&sibling.traits.interfaces) {
            let Some(other) = size(sibling) else {
                return false;
            };
            matching += usize::from(target == other);
        }
    }
    matching == 1
}

pub(crate) fn client_origin(client: &X11Client) -> Option<(i32, i32)> {
    let bounds = client.bounds?;
    Some((
        bounds.x.checked_add(client.shadow.0)?,
        bounds.y.checked_add(client.shadow.1)?,
    ))
}

/// Where the X11 client `id` sits, or `None` when it is not listed or its
/// bounds are unknown.
pub(crate) fn origin_of_client(clients: &[X11Client], id: u32) -> Option<(i32, i32)> {
    client_origin(clients.iter().find(|client| client.id == id)?)
}

#[cfg(test)]
#[path = "frame_match_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "frame_match_size_tests.rs"]
mod size_tests;
