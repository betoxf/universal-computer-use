use super::grab::DrawableInfo;
use super::grab::GrabRect;
use super::grab::MapState;
use super::grab::Raw;
use super::grab::{GrabError, unreadable};
use crate::system::x11::MonitorFault;
use crate::system::x11::protocol::FrameExtents;
use crate::system::x11::protocol::decode_frame_extents;
use crate::tree::Extents;
use x11rb::connection::Connection;
use x11rb::errors::ReplyError;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, Window};
use x11rb::rust_connection::RustConnection;

pub(crate) fn root_of(connection: &RustConnection, screen: usize) -> Result<Window, GrabError> {
    connection
        .setup()
        .roots
        .get(screen)
        .map(|screen| screen.root)
        .ok_or(GrabError::Fault(MonitorFault::Unreadable))
}

pub(crate) fn parent_of(parent: Window, root: Window) -> Option<u32> {
    (parent != x11rb::NONE && parent != root).then_some(parent)
}

pub(crate) fn reply_error(
    connection: &RustConnection,
    drawable: Window,
    error: ReplyError,
) -> GrabError {
    match error {
        ReplyError::X11Error(wire) => {
            GrabError::from_error_kind(wire.error_kind, || map_state_of(connection, drawable))
        }
        ReplyError::ConnectionError(_) => GrabError::Fault(MonitorFault::Unreadable),
    }
}

fn map_state_of(connection: &RustConnection, drawable: Window) -> MapState {
    connection
        .get_window_attributes(drawable)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .map_or(MapState::Unmapped, |attributes| attributes.map_state.into())
}

fn shadow_of(connection: &RustConnection, window: Window) -> Option<FrameExtents> {
    let atom = connection
        .intern_atom(false, b"_GTK_FRAME_EXTENTS")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let reply = connection
        .get_property(false, window, atom, AtomEnum::CARDINAL, 0, 4)
        .ok()?
        .reply()
        .ok()?;
    decode_frame_extents(reply.format, &reply.value)
}

pub(crate) fn describe(
    connection: &RustConnection,
    root: Window,
    window: Window,
) -> Result<DrawableInfo, GrabError> {
    let geometry = connection.get_geometry(window).map_err(unreadable)?;
    let attributes = connection
        .get_window_attributes(window)
        .map_err(unreadable)?;
    let tree = connection.query_tree(window).map_err(unreadable)?;
    let origin = connection
        .translate_coordinates(window, root, 0, 0)
        .map_err(unreadable)?;
    let geometry = geometry
        .reply()
        .map_err(|error| reply_error(connection, window, error))?;
    let attributes = attributes
        .reply()
        .map_err(|error| reply_error(connection, window, error))?;
    let tree = tree
        .reply()
        .map_err(|error| reply_error(connection, window, error))?;
    let origin = origin
        .reply()
        .map_err(|error| reply_error(connection, window, error))?;
    Ok(DrawableInfo {
        rect: Extents {
            x: i32::from(origin.dst_x),
            y: i32::from(origin.dst_y),
            width: i32::from(geometry.width),
            height: i32::from(geometry.height),
        },
        parent: parent_of(tree.parent, root),
        depth: geometry.depth,
        map_state: attributes.map_state.into(),
        override_redirect: attributes.override_redirect,
        shadow: shadow_of(connection, window),
    })
}

/// The bounding box of the damage reports seen on one window, in the
/// window's own coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::system::x11) struct DamageBounds {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl DamageBounds {
    pub(in crate::system::x11) fn of(x: i16, y: i16, width: u16, height: u16) -> Self {
        Self {
            left: i32::from(x),
            top: i32::from(y),
            right: i32::from(x) + i32::from(width),
            bottom: i32::from(y) + i32::from(height),
        }
    }

    pub(in crate::system::x11) fn merged(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    pub(in crate::system::x11) fn covers(self, rect: GrabRect) -> bool {
        rect.width > 0
            && rect.height > 0
            && self.left <= i32::from(rect.x)
            && self.top <= i32::from(rect.y)
            && self.right >= i32::from(rect.x) + i32::from(rect.width)
            && self.bottom >= i32::from(rect.y) + i32::from(rect.height)
    }
}

#[cfg(test)]
#[path = "damage_bounds_tests.rs"]
mod damage_bounds_tests;

const PIXEL_BYTES: usize = 4;

/// A rectangle inside a grabbed area, in the area's own coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::system::x11) struct Region {
    pub(in crate::system::x11) x: i32,
    pub(in crate::system::x11) y: i32,
    pub(in crate::system::x11) width: i32,
    pub(in crate::system::x11) height: i32,
}

fn pixel_at(raw: &Raw, x: usize, y: usize) -> Option<[u8; 3]> {
    let start = y * raw.stride + x * PIXEL_BYTES;
    let bytes = raw.data.get(start..start + 3)?;
    Some([bytes[0], bytes[1], bytes[2]])
}

/// Whether no pixel of the regions that lies inside both images is the same
/// in the two. A pixel equal to the screen's can be the screen's copy, which
/// can be the pixels of whatever covers the window, so only a region that
/// differs everywhere is the window's own paint. A grab with no pixel to
/// compare proves nothing.
pub(in crate::system::x11) fn differs_everywhere(
    screen: &Raw,
    pixmap: &Raw,
    regions: &[Region],
) -> bool {
    let width = screen.width.min(pixmap.width) as i32;
    let height = screen.height.min(pixmap.height) as i32;
    let mut compared = 0usize;
    for region in regions {
        let left = region.x.max(0);
        let top = region.y.max(0);
        let right = (region.x + region.width).min(width);
        let bottom = (region.y + region.height).min(height);
        for y in top..bottom {
            for x in left..right {
                let (x, y) = (x as usize, y as usize);
                if pixel_at(screen, x, y) == pixel_at(pixmap, x, y) {
                    return false;
                }
                compared += 1;
            }
        }
    }
    compared > 0
}

/// Whether a redirected pixmap is proven to hold the window's own paint over
/// the whole target: the repaint reports covered it, or the screen was read
/// and the pixmap differs from it everywhere. A missing screen read, a partial
/// repaint report and a partly differing pixmap are all unproven.
pub(in crate::system::x11) fn is_proven(
    damage_covered: bool,
    screen: Option<&Raw>,
    pixmap: &Raw,
    regions: &[Region],
) -> bool {
    damage_covered || screen.is_some_and(|shown| differs_everywhere(shown, pixmap, regions))
}

#[cfg(test)]
#[path = "unpainted_tests.rs"]
mod unpainted_tests;

pub(crate) fn read_compositing(
    connection: &RustConnection,
    screen: usize,
) -> Result<bool, GrabError> {
    let atom = connection
        .intern_atom(false, format!("_NET_WM_CM_S{screen}").as_bytes())
        .map_err(unreadable)?
        .reply()
        .map_err(unreadable)?
        .atom;
    let owner = connection
        .get_selection_owner(atom)
        .map_err(unreadable)?
        .reply()
        .map_err(unreadable)?
        .owner;
    Ok(owner != x11rb::NONE)
}
