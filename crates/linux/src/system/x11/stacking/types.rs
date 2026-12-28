use crate::system::x11::FrameExtents;
use crate::system::x11::protocol::DesktopPlacement;
use crate::system::x11::protocol::WindowFlags;
use crate::system::x11::protocol::WindowKind;
use crate::system::x11::{ClientList, X11Read};
use crate::tree::Extents;
use agent_desktop_core::Deadline;
use x11rb::cookie::Cookie;
use x11rb::protocol::shape::{ConnectionExt, GetRectanglesReply, SK};
use x11rb::protocol::xproto::Window;
use x11rb::rust_connection::RustConnection;

/// The stacking order at one instant: managed clients bottom to top, the
/// current desktop, and the mapped override-redirect windows above the target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StackingSnapshot {
    pub(crate) current_desktop: Option<u32>,
    pub(crate) stack: Vec<StackedWindow>,
    pub(crate) override_redirect_above: Vec<Extents>,
    /// The part of those windows that takes pointer events, by window id, in
    /// root coordinates: their input region. A window whose region could not
    /// be read, and one with an empty region, contribute nothing.
    pub(crate) override_redirect_receiving: Vec<(u32, Extents)>,
    /// The titles of those windows that have one, by window id.
    pub(crate) override_redirect_names: Vec<(u32, String)>,
    /// Every managed client above the target and every viewable
    /// override-redirect window above its frame, bottom to top in the order
    /// the display server stacks them. Empty when that order was not read.
    pub(crate) layers: Vec<Layer>,
}

/// One entry of the order the display server picks input in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layer {
    Managed(u32),
    OverrideRedirect { id: u32, bounds: Extents },
}

/// One managed client in the stacking order: its flags, desktop, type, client
/// rectangle in root coordinates and the border drawn around it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StackedWindow {
    pub(crate) id: u32,
    pub(crate) flags: WindowFlags,
    pub(crate) desktop: DesktopPlacement,
    pub(crate) kind: WindowKind,
    pub(crate) client: Extents,
    pub(crate) extents: FrameExtents,
    pub(crate) shadow: (i32, i32, i32, i32),
}

pub(in crate::system::x11) struct StackSelection {
    pub(in crate::system::x11) ids: Vec<Window>,
    pub(in crate::system::x11) overlays: Overlays,
}

pub(in crate::system::x11) struct RootStackEvidence {
    pub(in crate::system::x11) viewable: bool,
    pub(in crate::system::x11) override_redirect: bool,
    pub(in crate::system::x11) siblings: Vec<Window>,
    pub(in crate::system::x11) managed_frames: Vec<(Window, Window)>,
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub(in crate::system::x11) struct Overlays {
    pub(in crate::system::x11) bounds: Vec<crate::tree::Extents>,
    pub(in crate::system::x11) receiving: Vec<(u32, crate::tree::Extents)>,
    pub(in crate::system::x11) names: Vec<(u32, String)>,
    pub(in crate::system::x11) windows: Vec<(u32, crate::tree::Extents)>,
}

/// The atom ids of the `_NET_WM_WINDOW_TYPE` values that name a kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TypeAtoms {
    pub(crate) normal: u32,
    pub(crate) dialog: u32,
    pub(crate) utility: u32,
    pub(crate) menu: [u32; 3],
    pub(crate) dock: u32,
    pub(crate) desktop: u32,
}

pub(in crate::system::x11) type InputRequest<'c> =
    Option<Cookie<'c, RustConnection, GetRectanglesReply>>;

pub(in crate::system::x11) fn request(
    connection: &RustConnection,
    window: Window,
) -> InputRequest<'_> {
    connection.shape_get_rectangles(window, SK::INPUT).ok()
}

/// The input region of a window as rectangles in root coordinates, `origin`
/// being the window's inside corner. A region that could not be read is
/// empty, which claims nothing.
pub(in crate::system::x11) fn rectangles(
    request: InputRequest<'_>,
    origin: (i32, i32),
) -> Vec<Extents> {
    let Some(reply) = request.and_then(|cookie| cookie.reply().ok()) else {
        return Vec::new();
    };
    reply
        .rectangles
        .into_iter()
        .map(|rect| Extents {
            x: origin.0 + i32::from(rect.x),
            y: origin.1 + i32::from(rect.y),
            width: i32::from(rect.width),
            height: i32::from(rect.height),
        })
        .collect()
}

/// Where stacking evidence comes from. The real source talks to the display
/// server; tests supply a fixed answer. `target_client` selects which
/// override-redirect windows count as above. The `_within` reads never wait
/// longer than the caller's deadline.
pub(crate) trait StackingSource: Send + Sync {
    fn read_within(&self, target_client: u32, deadline: Deadline) -> X11Read<StackingSnapshot>;

    /// The managed clients, for finding the client of a listed window. A
    /// source that cannot list them says so, and no window maps to a client.
    fn clients_within(&self, _deadline: Deadline) -> X11Read<ClientList> {
        X11Read::Unavailable
    }
}
