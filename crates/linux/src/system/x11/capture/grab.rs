use super::drawable::{describe, reply_error, root_of};
use crate::system::capture::pixels::{MAX_PIXELS, VisualFormat};
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::x11::protocol::FrameExtents;
use crate::system::x11::stacking::bounded;
use crate::system::x11::{MonitorFault, fault_of_connect};
use crate::tree::Extents;
use agent_desktop_core::Deadline;
use agent_desktop_core::{AdapterError, ErrorCode};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::ErrorKind;
use x11rb::protocol::xproto;
use x11rb::protocol::xproto::{ConnectionExt, ImageFormat, Window};
use x11rb::protocol::xproto::{ImageOrder, Setup};
use x11rb::protocol::xproto::{VisualClass, Visualtype};
use x11rb::rust_connection::RustConnection;

const ROOT: u32 = 0;
const WIRE_PIXEL_BYTES: usize = 4;

pub(crate) struct Raw {
    pub(crate) data: Vec<u8>,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) stride: usize,
    pub(crate) format: VisualFormat,
}

/// The real grabber: it connects on every call and keeps nothing, because a
/// connection kept between calls would outlive a server that stopped answering.
pub(crate) struct DisplayGrabber<'a> {
    caps: &'a SessionCapabilities,
}

impl<'a> DisplayGrabber<'a> {
    pub(crate) fn new(caps: &'a SessionCapabilities) -> Self {
        Self { caps }
    }
}

fn display_of(caps: &SessionCapabilities) -> Result<String, GrabError> {
    let unreachable = |what: &str| GrabError::Fault(MonitorFault::Unreachable(what.to_owned()));
    match caps.desktop() {
        DesktopTransport::X11Native(display) => Ok(display.clone()),
        DesktopTransport::Wayland(_) => Err(unreachable("a Wayland session")),
        DesktopTransport::BusOnly(_) => Err(unreachable("no display")),
    }
}

fn on_display<T: Send + 'static>(
    caps: &SessionCapabilities,
    deadline: Deadline,
    work: impl FnOnce(&RustConnection, usize) -> Result<T, GrabError> + Send + 'static,
) -> Result<T, GrabError> {
    let display = display_of(caps)?;
    bounded(deadline, Err(GrabError::Timeout), move || {
        let (connection, screen) = crate::system::x11::bounded::connect(&display)
            .map_err(|error| GrabError::Fault(fault_of_connect(&error)))?;
        work(&connection, screen)
    })
}

fn window_of(connection: &RustConnection, screen: usize, id: u32) -> Result<Window, GrabError> {
    match id {
        ROOT => root_of(connection, screen),
        window => Ok(window),
    }
}

pub(in crate::system::x11) fn read_strips(
    connection: &RustConnection,
    drawable: Window,
    rect: GrabRect,
    deadline: Deadline,
    visual: Option<u32>,
) -> Result<Raw, GrabError> {
    let unreadable = GrabError::Fault(MonitorFault::Unreadable);
    if u64::from(rect.width) * u64::from(rect.height) > MAX_PIXELS {
        return Err(GrabError::Resource);
    }
    let limit = connection.maximum_request_bytes();
    let strips = rect.strips(usize::from(rect.width) * WIRE_PIXEL_BYTES, limit)?;
    let mut data =
        Vec::with_capacity(usize::from(rect.width) * usize::from(rect.height) * WIRE_PIXEL_BYTES);
    let mut format = None;
    let mut stride = 0;
    for strip in strips {
        if deadline.is_expired() {
            return Err(GrabError::Timeout);
        }
        let reply = connection
            .get_image(
                ImageFormat::Z_PIXMAP,
                drawable,
                strip.x,
                strip.y,
                strip.width,
                strip.height,
                !0,
            )
            .map_err(|_| GrabError::Fault(MonitorFault::Unreadable))?
            .reply()
            .map_err(|error| reply_error(connection, drawable, error))?;
        let rows = usize::from(strip.height);
        if reply.data.len() % rows != 0 || (stride != 0 && stride != reply.data.len() / rows) {
            return Err(unreadable);
        }
        stride = reply.data.len() / rows;
        if format.is_none() {
            format = Some(
                format_of(
                    connection.setup(),
                    reply.depth,
                    visual.unwrap_or(reply.visual),
                )
                .ok_or(unreadable.clone())?,
            );
        }
        data.extend_from_slice(&reply.data);
    }
    Ok(Raw {
        data,
        width: u32::from(rect.width),
        height: u32::from(rect.height),
        stride,
        format: format.ok_or(unreadable)?,
    })
}

impl DisplayGrabber<'_> {
    /// Reads facts from the display. A drawable of `0` names the root window
    /// of the session's screen, for both `describe` and `grab`.
    pub(crate) fn describe(
        &self,
        window: u32,
        deadline: Deadline,
    ) -> Result<DrawableInfo, GrabError> {
        on_display(self.caps, deadline, move |connection, screen| {
            let root = root_of(connection, screen)?;
            describe(connection, root, window_of(connection, screen, window)?)
        })
    }

    pub(crate) fn grab(
        &self,
        drawable: u32,
        rect: GrabRect,
        deadline: Deadline,
    ) -> Result<Raw, GrabError> {
        on_display(self.caps, deadline, move |connection, screen| {
            let target = window_of(connection, screen, drawable)?;
            read_strips(connection, target, rect, deadline, None)
        })
    }

    pub(crate) fn compositing(&self, deadline: Deadline) -> Result<bool, GrabError> {
        on_display(self.caps, deadline, super::drawable::read_compositing)
    }

    pub(crate) fn grab_redirected(
        &self,
        window: u32,
        rect: GrabRect,
        deadline: Deadline,
    ) -> Result<Raw, GrabError> {
        on_display(self.caps, deadline, move |connection, _| {
            super::composite::grab_redirected(connection, window, rect, deadline)
        })
    }
}

#[cfg(test)]
#[path = "grab_tests.rs"]
mod grab_tests;

pub(crate) fn masks_of(visual: &Visualtype) -> [u32; 3] {
    if visual.class == VisualClass::TRUE_COLOR {
        [visual.red_mask, visual.green_mask, visual.blue_mask]
    } else {
        [0; 3]
    }
}

#[cfg(test)]
#[path = "channel_masks_tests.rs"]
mod channel_masks_tests;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DrawableInfo {
    pub(crate) rect: Extents,
    pub(crate) parent: Option<u32>,
    pub(crate) depth: u8,
    pub(crate) map_state: MapState,
    pub(crate) override_redirect: bool,
    /// `_GTK_FRAME_EXTENTS`: the client-side shadow a GTK window draws
    /// inside its own drawable, absent for a window with none.
    pub(crate) shadow: Option<FrameExtents>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GrabRect {
    pub(crate) x: i16,
    pub(crate) y: i16,
    pub(crate) width: u16,
    pub(crate) height: u16,
}

impl GrabRect {
    pub(crate) fn strips(self, row_bytes: usize, limit: usize) -> Result<Vec<Self>, GrabError> {
        let rows = limit / row_bytes.max(1);
        if rows == 0 {
            return Err(GrabError::Resource);
        }
        let rows = rows.min(usize::from(self.height));
        let mut strips = Vec::with_capacity(usize::from(self.height).div_ceil(rows));
        let mut done = 0usize;
        while done < usize::from(self.height) {
            let take = rows.min(usize::from(self.height) - done);
            let y =
                i16::try_from(i32::from(self.y) + done as i32).map_err(|_| GrabError::Resource)?;
            strips.push(Self {
                y,
                height: take as u16,
                ..self
            });
            done += take;
        }
        Ok(strips)
    }
}

#[cfg(test)]
#[path = "grab_rect_tests.rs"]
mod grab_rect_tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MapState {
    Viewable,
    Unviewable,
    Unmapped,
}

impl From<xproto::MapState> for MapState {
    fn from(state: xproto::MapState) -> Self {
        match state {
            xproto::MapState::VIEWABLE => Self::Viewable,
            xproto::MapState::UNVIEWABLE => Self::Unviewable,
            _ => Self::Unmapped,
        }
    }
}

pub(crate) fn format_of(setup: &Setup, depth: u8, visual_id: u32) -> Option<VisualFormat> {
    let visual = setup
        .roots
        .iter()
        .flat_map(|screen| screen.allowed_depths.iter())
        .flat_map(|depth| depth.visuals.iter())
        .find(|visual| visual.visual_id == visual_id)?;
    let format = setup
        .pixmap_formats
        .iter()
        .find(|format| format.depth == depth)?;
    let [red_mask, green_mask, blue_mask] = masks_of(visual);
    Some(VisualFormat {
        red_mask,
        green_mask,
        blue_mask,
        bits_per_pixel: format.bits_per_pixel,
        depth,
        scanline_pad: format.scanline_pad,
        msb_first: setup.image_byte_order == ImageOrder::MSB_FIRST,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GrabError {
    Gone,
    Unviewable,
    OffScreen,
    Resource,
    Fault(MonitorFault),
    Timeout,
    UnprovenPaint,
}

pub(crate) fn unreadable<E>(_: E) -> GrabError {
    GrabError::Fault(MonitorFault::Unreadable)
}

impl GrabError {
    pub(crate) fn from_error_kind(kind: ErrorKind, map_state: impl FnOnce() -> MapState) -> Self {
        match kind {
            ErrorKind::Window | ErrorKind::Drawable => Self::Gone,
            ErrorKind::Alloc => Self::Resource,
            ErrorKind::Match => match map_state() {
                MapState::Viewable => Self::OffScreen,
                MapState::Unviewable | MapState::Unmapped => Self::Unviewable,
            },
            _ => Self::Fault(MonitorFault::Unreadable),
        }
    }
}

impl From<GrabError> for AdapterError {
    fn from(error: GrabError) -> Self {
        let failed = |message: &str| AdapterError::new(ErrorCode::ActionFailed, message);
        match error {
            GrabError::Gone => AdapterError::new(
                ErrorCode::WindowNotFound,
                "The window no longer exists on the display",
            ),
            GrabError::Unviewable => {
                failed("The window is not visible, so it has no pixels to capture")
            }
            GrabError::OffScreen => failed("The window is not fully on the screen"),
            GrabError::Resource => failed("The display server could not allocate the capture"),
            GrabError::Fault(MonitorFault::Unreachable(address)) => AdapterError::new(
                ErrorCode::PlatformNotSupported,
                format!("No display server answers at {address}"),
            ),
            GrabError::Fault(MonitorFault::Denied(reason)) => AdapterError::new(
                ErrorCode::PlatformNotSupported,
                format!("The display server refused the capture connection: {reason}"),
            ),
            GrabError::Fault(MonitorFault::Unreadable) => {
                failed("The display server sent a reply capture cannot use")
            }
            GrabError::Timeout => {
                AdapterError::timeout("The display server did not answer in time")
            }
            GrabError::UnprovenPaint => failed("The window's own paint could not be proven"),
        }
    }
}

#[cfg(test)]
#[path = "grab_error_tests.rs"]
mod grab_error_tests;
