use super::X11Read;
use super::control::ActivateError;
use super::stacking::bounded;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::x11::stacking::decode::{decode_current_desktop, decode_desktop};
use crate::tree::Extents;
use agent_desktop_core::Deadline;
use x11rb::connection::Connection;
use x11rb::protocol::res::{ClientIdMask, ClientIdSpec, ConnectionExt as ResExt};
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt, GetPropertyReply, Window};
use x11rb::rust_connection::RustConnection;

/// The display window control reaches: the X11 session's own, or on a
/// Wayland session the display of its Xwayland, which `DISPLAY` names.
pub(in crate::system) fn x11_display(caps: &SessionCapabilities) -> Option<String> {
    caps.x11_control().map(str::to_owned)
}

pub(super) fn native_display(caps: &SessionCapabilities) -> Option<String> {
    match caps.desktop() {
        DesktopTransport::X11Native(display) => Some(display.clone()),
        _ => None,
    }
}

pub(in crate::system) fn connect(
    display: Option<&str>,
) -> Result<(RustConnection, u32), ActivateError> {
    open(display.ok_or(ActivateError::NoDisplay)?).ok_or(ActivateError::NoDisplay)
}

/// Runs a read of the session's display on a bounded thread. A Wayland
/// session with no Xwayland answering is `NotX11`, and a session with no
/// display is `Unavailable`, both without a connection being kept.
pub(super) fn route<T: Send + 'static>(
    caps: &SessionCapabilities,
    deadline: Deadline,
    read: impl FnOnce(String) -> X11Read<T> + Send + 'static,
) -> X11Read<T> {
    match (caps.desktop(), caps.xwayland()) {
        (DesktopTransport::X11Native(display), _) => {
            let display = display.clone();
            bounded(deadline, X11Read::Unavailable, move || read(display))
        }
        (DesktopTransport::Wayland(_), Some(display)) => {
            let display = display.to_owned();
            match bounded(deadline, X11Read::Unavailable, move || read(display)) {
                X11Read::Unavailable => X11Read::NotX11,
                answered => answered,
            }
        }
        (DesktopTransport::Wayland(_), None) => X11Read::NotX11,
        (DesktopTransport::BusOnly(_), _) => X11Read::Unavailable,
    }
}

pub(crate) fn open(display: &str) -> Option<(RustConnection, Window)> {
    let (connection, screen) = super::bounded::connect(display).ok()?;
    let root = connection.setup().roots.get(screen)?.root;
    Some((connection, root))
}

/// The atoms of `names`, interned in one pipelined round trip.
pub(super) fn atoms(connection: &RustConnection, names: &[&[u8]]) -> Option<Vec<Atom>> {
    let cookies: Vec<_> = names
        .iter()
        .map(|name| connection.intern_atom(false, name).ok())
        .collect::<Option<_>>()?;
    cookies
        .into_iter()
        .map(|cookie| cookie.reply().ok().map(|reply| reply.atom))
        .collect()
}

pub(super) fn property(
    connection: &RustConnection,
    window: Window,
    name: Atom,
    kind: impl Into<Atom>,
    longs: u32,
) -> Option<GetPropertyReply> {
    connection
        .get_property(false, window, name, kind, 0, longs)
        .ok()?
        .reply()
        .ok()
}

/// The 32-bit values of a property, empty when the property is absent. A
/// value of another width or one cut short by the length asked for is `None`,
/// which reads as unknown and never as empty.
pub(super) fn longs(format: u8, value: &[u8], bytes_after: u32) -> Option<Vec<u32>> {
    if bytes_after != 0 {
        return None;
    }
    if value.is_empty() {
        return Some(Vec::new());
    }
    super::protocol::decode_cardinals(format, value)
}

const CARDINAL_BYTES: usize = 4;
const THIRTY_TWO_BITS: u8 = 32;
const EIGHT_BITS: u8 = 8;

/// The 32-bit values of a property in the byte order the connection uses. A
/// property of another width, or one that ends inside a value, is rejected
/// instead of being read short.
pub(crate) fn decode_cardinals(format: u8, bytes: &[u8]) -> Option<Vec<u32>> {
    if format != THIRTY_TWO_BITS || !bytes.len().is_multiple_of(CARDINAL_BYTES) {
        return None;
    }
    Some(
        bytes
            .chunks_exact(CARDINAL_BYTES)
            .map(|chunk| u32::from_ne_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
            .collect(),
    )
}

/// `_NET_FRAME_EXTENTS`: left, right, top, bottom.
pub(crate) fn decode_frame_extents(format: u8, bytes: &[u8]) -> Option<FrameExtents> {
    match decode_cardinals(format, bytes)?.as_slice() {
        [left, right, top, bottom] => Some(FrameExtents {
            left: *left,
            right: *right,
            top: *top,
            bottom: *bottom,
        }),
        _ => None,
    }
}

/// `_GTK_FRAME_EXTENTS` as left, top, right, bottom; zero where the window has
/// no client-side shadow or the property is unreadable.
pub(crate) fn decode_shadow(format: u8, bytes: &[u8]) -> (i32, i32, i32, i32) {
    decode_frame_extents(format, bytes).map_or((0, 0, 0, 0), |extents| {
        let side = |value: u32| i32::try_from(value).unwrap_or(0);
        (
            side(extents.left),
            side(extents.top),
            side(extents.right),
            side(extents.bottom),
        )
    })
}

/// A `_NET_WM_NAME` title (UTF-8). Invalid UTF-8 is replaced, never an error.
pub(crate) fn decode_wide_title(utf8: Option<(u8, &[u8])>) -> String {
    utf8.filter(|(format, _)| *format == EIGHT_BITS)
        .map(|(_, bytes)| String::from_utf8_lossy(bytes).into_owned())
        .unwrap_or_default()
}

/// A `WM_NAME` title (Latin-1).
pub(crate) fn decode_narrow_title(latin1: Option<(u8, &[u8])>) -> String {
    latin1
        .filter(|(format, _)| *format == EIGHT_BITS)
        .map(|(_, bytes)| bytes.iter().map(|byte| char::from(*byte)).collect())
        .unwrap_or_default()
}

/// A window title from `_NET_WM_NAME` (UTF-8) or, when that is absent or
/// empty, `WM_NAME` (Latin-1).
pub(crate) fn decode_title(utf8: Option<(u8, &[u8])>, latin1: Option<(u8, &[u8])>) -> String {
    let wide = decode_wide_title(utf8);
    if wide.is_empty() {
        decode_narrow_title(latin1)
    } else {
        wide
    }
}

#[cfg(test)]
#[path = "snapshot_tests.rs"]
mod snapshot_tests;

pub(super) fn pid(connection: &RustConnection, window: u32) -> Option<u32> {
    let reply = connection
        .res_query_client_ids(&[ClientIdSpec {
            client: window,
            mask: ClientIdMask::LOCAL_CLIENT_PID,
        }])
        .ok()?
        .reply()
        .ok()?;
    let ids: Vec<_> = reply
        .ids
        .iter()
        .filter(|id| id.spec.mask == ClientIdMask::LOCAL_CLIENT_PID)
        .flat_map(|id| id.value.iter().copied())
        .collect();
    match ids.as_slice() {
        [pid] if *pid != 0 => Some(*pid),
        _ => None,
    }
}

/// Which virtual desktop a window lives on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DesktopPlacement {
    Sticky,
    On(u32),
    Unknown,
}

const MAX_CLIENTS: u32 = 4_096;

/// The virtual desktop the session shows and the one each managed window is
/// on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Desktops {
    pub(crate) current: Option<u32>,
    pub(crate) placements: Vec<(u32, DesktopPlacement)>,
}

impl Desktops {
    /// Whether the window is on a desktop other than the one shown. A window
    /// on every desktop, or one whose desktop is unknown, is not.
    pub(crate) fn hides(&self, client: u32) -> bool {
        let Some(current) = self.current else {
            return false;
        };
        self.placements.iter().any(|(id, placement)| {
            *id == client && matches!(placement, DesktopPlacement::On(on) if *on != current)
        })
    }
}

/// Reads the desktops of the session's X11 display, or `None` when the
/// session is not X11 or the window manager publishes none.
pub(crate) fn read_desktops(caps: &SessionCapabilities) -> Option<Desktops> {
    let display = crate::system::x11::protocol::native_display(caps)?;
    let (connection, root) = open(&display)?;
    let [current, list, desktop] = <[u32; 3]>::try_from(atoms(
        &connection,
        &[
            b"_NET_CURRENT_DESKTOP",
            b"_NET_CLIENT_LIST",
            b"_NET_WM_DESKTOP",
        ],
    )?)
    .ok()?;
    let current = property(&connection, root, current, AtomEnum::CARDINAL, 1)
        .and_then(|reply| decode_current_desktop(reply.format, &reply.value));
    let listed = property(&connection, root, list, AtomEnum::WINDOW, MAX_CLIENTS)
        .and_then(|reply| longs(reply.format, &reply.value, reply.bytes_after))?;
    let placements = listed
        .into_iter()
        .filter_map(|window| {
            let reply = property(&connection, window, desktop, AtomEnum::CARDINAL, 1)?;
            Some((window, decode_desktop(reply.format, &reply.value)))
        })
        .collect();
    Some(Desktops {
        current,
        placements,
    })
}

#[cfg(test)]
#[path = "desktops_tests.rs"]
mod desktops_tests;

/// The border a window manager draws around a client, in pixels, in the order
/// `_NET_FRAME_EXTENTS` defines: left, right, top, bottom.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct FrameExtents {
    pub(crate) left: u32,
    pub(crate) right: u32,
    pub(crate) top: u32,
    pub(crate) bottom: u32,
}

/// What is known of a listed window for finding its X11 client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FrameFacts {
    pub(crate) pid: u32,
    pub(crate) title: String,
    pub(crate) extents: Option<Extents>,
    pub(crate) global_position: bool,
    /// A complete application-frame read proved this is an unnamed GTK4
    /// modal panel whose size no other accessible window can claim.
    pub(crate) size_identity: bool,
}

/// What the display server says about the window of one listed frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FrameWindow {
    /// No client could be named: the session is not X11, no manager answers,
    /// or the frame matches no client.
    Unknown,
    /// Several clients answer to the frame and nothing tells them apart. The
    /// flag is what they all say about being hidden, when they agree.
    Tied { hidden: Option<bool> },
    /// The one client of the frame, and its state.
    Client(WindowX11State),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PopupWindow {
    pub(crate) id: u32,
    pub(crate) bounds: Extents,
    /// The managed client `WM_TRANSIENT_FOR` names, where the toolkit sets it.
    pub(crate) transient_for: Option<u32>,
}

/// One top-level window of a process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Toplevel {
    pub(crate) id: u32,
    pub(crate) title: String,
    pub(crate) kind: WindowKind,
    pub(crate) transient: bool,
}

/// The window-manager state bits of one client that the stacking verdict reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowFlags {
    pub(crate) hidden: bool,
    pub(crate) above: bool,
    pub(crate) mapped: bool,
}

/// What a window manager's window type says a window is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowKind {
    Normal,
    Dialog,
    Utility,
    Menu,
    Dock,
    Desktop,
    Other,
}

/// What the display server says about the client of one listed window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowX11State {
    pub(crate) client_id: u32,
    pub(crate) hidden: bool,
    pub(crate) client_origin: (i32, i32),
    pub(crate) shadow: (i32, i32, i32, i32),
}
