use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, Window};
use x11rb::rust_connection::RustConnection;

use super::selection::frame_of;
use super::{Got, MAX_TITLE_LONGS, Stop, answer, property, value};
use crate::system::x11::protocol::decode_title;
use crate::system::x11::stacking::types::StackedWindow;
use crate::tree::Extents;

/// The managed clients above the target and the override-redirect windows
/// above its frame in the one order the display server stacks the root's
/// children, bottom to top. A client's place is its frame's, so a frame that
/// is not found or is shared leaves the order unread.
pub(super) fn layers_above(
    connection: &RustConnection,
    root: Window,
    stack: &[StackedWindow],
    overrides: &[(u32, Extents)],
) -> Got<Vec<crate::system::x11::stacking::types::Layer>> {
    let siblings = answer(connection.query_tree(root).ok())?.children;
    let place = |window: Window| siblings.iter().position(|sibling| *sibling == window);
    let mut layers = Vec::new();
    for window in stack.iter().skip(1) {
        let frame = frame_of(connection, root, window.id)?;
        layers.push((
            place(frame).ok_or(Stop::Failed)?,
            crate::system::x11::stacking::types::Layer::Managed(window.id),
        ));
    }
    for (id, bounds) in overrides {
        layers.push((
            place(*id).ok_or(Stop::Failed)?,
            crate::system::x11::stacking::types::Layer::OverrideRedirect {
                id: *id,
                bounds: *bounds,
            },
        ));
    }
    layers.sort_by_key(|(position, _)| *position);
    Ok(layers.into_iter().map(|(_, layer)| layer).collect())
}

/// The titles of the windows that take the pointer, `_NET_WM_NAME` first and
/// `WM_NAME` after, one read per window however many rectangles it has.
pub(super) fn titles(
    connection: &RustConnection,
    receiving: &[(u32, Extents)],
) -> Got<Vec<(u32, String)>> {
    let mut ids: Vec<u32> = receiving.iter().map(|(id, _)| *id).collect();
    ids.dedup();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let atom = |name: &[u8]| answer(connection.intern_atom(false, name).ok()).map(|r| r.atom);
    let (wide_name, utf8) = (atom(b"_NET_WM_NAME")?, atom(b"UTF8_STRING")?);
    let reads: Vec<_> = ids
        .iter()
        .map(|id| {
            (
                property(connection, *id, wide_name, utf8, MAX_TITLE_LONGS),
                property(
                    connection,
                    *id,
                    AtomEnum::WM_NAME.into(),
                    AtomEnum::STRING,
                    MAX_TITLE_LONGS,
                ),
            )
        })
        .collect();
    let mut named = Vec::new();
    for (id, (wide, narrow)) in ids.into_iter().zip(reads) {
        let (wide, narrow) = match (value(wide), value(narrow)) {
            (Ok(wide), Ok(narrow)) => (wide, narrow),
            (Err(Stop::Failed), _) | (_, Err(Stop::Failed)) => return Err(Stop::Failed),
            _ => continue,
        };
        let title = decode_title(
            Some((wide.0, wide.1.as_slice())),
            Some((narrow.0, narrow.1.as_slice())),
        );
        if !title.is_empty() {
            named.push((id, title));
        }
    }
    Ok(named)
}
