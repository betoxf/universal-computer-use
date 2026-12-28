use super::ActivateError;
use crate::input::x11::io_cutoff::IoCutoff;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::process::identity::Identity;
use crate::system::process::liveness;
use crate::system::x11::control::ControlError;
use crate::system::x11::protocol::connect;
use crate::system::x11::reader::atom;
use crate::system::x11::stacking::bounded;
use agent_desktop_core::Deadline;
use std::os::fd::AsFd;
use std::time::Duration;
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ConnectionExt, CreateWindowAux, EventMask, PropMode, WindowClass,
};
use x11rb::rust_connection::RustConnection;

/// How long a window manager gets to make the window active before the
/// request counts as ignored. Openbox answered within 2 to 4 ms (`L27-3`).
pub(crate) const ACTIVATION_GRACE: Duration = Duration::from_millis(2_000);

const EVENT_POLL: Duration = Duration::from_millis(2);

/// The display server's current time, the stamp a request made now should
/// carry. A server only tells its time through an event, so a property on a
/// window made for the purpose is touched and the notification polled for
/// until `deadline`.
pub(in crate::system::x11) fn server_time(
    connection: &RustConnection,
    root: u32,
    deadline: agent_desktop_core::Deadline,
) -> Option<u32> {
    let property = atom(connection, b"WM_CLASS")?;
    let window = connection.generate_id().ok()?;
    connection
        .create_window(
            0,
            window,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )
        .ok()?;
    connection
        .change_property(
            PropMode::APPEND,
            window,
            property,
            AtomEnum::STRING,
            8,
            0,
            &[],
        )
        .ok()?;
    connection.flush().ok()?;
    let stamp = loop {
        match connection.poll_for_event() {
            Ok(Some(Event::PropertyNotify(event))) => break Some(event.time),
            Ok(Some(_)) => {}
            Ok(None) if deadline.is_expired() => break None,
            Ok(None) => std::thread::sleep(EVENT_POLL.min(deadline.remaining())),
            Err(_) => break None,
        }
    };
    let _ = connection.destroy_window(window);
    let _ = connection.flush();
    stamp
}

/// The first window the property holds, or `None` when it is unset, names no
/// window or cannot be read.
pub(crate) fn first_window(
    connection: &RustConnection,
    window: u32,
    property: Atom,
) -> Option<u32> {
    let reply = connection
        .get_property(false, window, property, AtomEnum::WINDOW, 0, 1)
        .ok()?
        .reply()
        .ok()?;
    let bytes: [u8; 4] = reply.value.get(..4)?.try_into().ok()?;
    Some(u32::from_ne_bytes(bytes)).filter(|id| *id != 0)
}

/// The two phases apart: `prepare` runs on a worker the deadline can abandon,
/// `send` only on the calling thread and only with what `prepare` returned in
/// time.
pub(crate) fn request_via<P: Send + 'static>(
    deadline: agent_desktop_core::Deadline,
    prepare: impl FnOnce(agent_desktop_core::Deadline) -> Result<P, ActivateError> + Send + 'static,
    send: impl FnOnce(P) -> Result<(), ActivateError>,
) -> Result<(), ActivateError> {
    let prepared = bounded(deadline, Err(ActivateError::SendFailed), move || {
        prepare(deadline)
    })?;
    send(prepared)
}

/// The window the manager says is active within `budget`, or `None` when it
/// names none, cannot be asked or does not answer in time.
pub(crate) fn active_window_within(caps: &SessionCapabilities, budget: Duration) -> Option<u32> {
    let deadline = agent_desktop_core::Deadline::from_duration(budget).ok()?;
    let display = caps.x11_control().map(str::to_owned);
    bounded(deadline, None, move || {
        let (connection, root) = connect(display.as_deref()).ok()?;
        let active = atom(&connection, b"_NET_ACTIVE_WINDOW")?;
        first_window(&connection, root, active)
    })
}

pub(in crate::system::x11) const MESSAGE_LONGS: usize = 5;

pub(in crate::system::x11) const FORMAT_LONGS: u8 = 32;

pub(in crate::system::x11) type MessageData = [u32; MESSAGE_LONGS];

/// The source indication of a request: 2 says a pager or automation tool is
/// asking, the form `xdotool` and `wmctrl` send.
pub(in crate::system::x11) const SOURCE_TOOL: u32 = 2;

/// The gravity of a `_NET_MOVERESIZE_WINDOW` request that places the window.
/// Static gravity (10) makes x and y the position of the client rectangle,
/// not of the frame the window manager draws around it.
pub(in crate::system::x11) const MOVE_GRAVITY: u32 = 10;

/// The gravity of a request that only resizes. Gravity 0 takes the window's
/// own hint, which kept the position of GTK3, GTK4 and Qt clients under
/// openbox; static gravity moved GTK clients and north-west gravity moved Qt
/// clients by the frame extents.
pub(in crate::system::x11) const RESIZE_GRAVITY: u32 = 0;

const FLAG_X: u32 = 1 << 8;
const FLAG_Y: u32 = 1 << 9;
const FLAG_WIDTH: u32 = 1 << 10;
const FLAG_HEIGHT: u32 = 1 << 11;
const SOURCE_SHIFT: u32 = 12;
const ICONIC_STATE: u32 = 3;
const DETAIL_BELOW: u32 = 1;

/// `_NET_MOVERESIZE_WINDOW`: only the fields that are `Some` are flagged, the
/// others are sent as zero. A request that places the window uses static
/// gravity and one that only resizes it uses the window's own gravity.
pub(in crate::system::x11) fn move_resize(
    x: Option<i32>,
    y: Option<i32>,
    width: Option<u32>,
    height: Option<u32>,
) -> MessageData {
    let gravity = if x.is_some() || y.is_some() {
        MOVE_GRAVITY
    } else {
        RESIZE_GRAVITY
    };
    let flags = gravity
        | (u32::from(x.is_some()) * FLAG_X)
        | (u32::from(y.is_some()) * FLAG_Y)
        | (u32::from(width.is_some()) * FLAG_WIDTH)
        | (u32::from(height.is_some()) * FLAG_HEIGHT)
        | (SOURCE_TOOL << SOURCE_SHIFT);
    [
        flags,
        x.unwrap_or(0) as u32,
        y.unwrap_or(0) as u32,
        width.unwrap_or(0),
        height.unwrap_or(0),
    ]
}

/// `_NET_WM_STATE` adding or removing both maximized atoms in one message.
pub(in crate::system::x11) fn maximize(add: bool, vertical: Atom, horizontal: Atom) -> MessageData {
    let action = u32::from(add);
    [action, vertical, horizontal, SOURCE_TOOL, 0]
}

/// `_NET_RESTACK_WINDOW` placing the window directly below `sibling`, from a
/// tool. The window manager stacks it without activating it.
pub(in crate::system::x11) fn restack_below(sibling: u32) -> MessageData {
    [SOURCE_TOOL, sibling, DETAIL_BELOW, 0, 0]
}

/// ICCCM `WM_CHANGE_STATE` asking for the iconic state.
pub(in crate::system::x11) fn iconify() -> MessageData {
    [ICONIC_STATE, 0, 0, 0, 0]
}

/// `_NET_ACTIVE_WINDOW` from a tool with timestamp 0, the form that
/// un-minimized GTK3, GTK4 and Qt windows every time under mutter, where a
/// server-time stamp did not.
pub(crate) fn activate() -> MessageData {
    [SOURCE_TOOL, 0, 0, 0, 0]
}

/// `_NET_CLOSE_WINDOW` stamped with the server time of the request.
pub(in crate::system::x11) fn close(timestamp: u32) -> MessageData {
    [timestamp, SOURCE_TOOL, 0, 0, 0]
}

pub(in crate::system::x11) struct ServerGrab<'a> {
    connection: &'a RustConnection,
    _cutoff: IoCutoff,
}

impl<'a> ServerGrab<'a> {
    pub(in crate::system::x11) fn acquire(
        connection: &'a RustConnection,
        deadline: Deadline,
    ) -> Result<Self, ControlError> {
        if deadline.is_expired() {
            return Err(ControlError::TimedOut);
        }
        let cutoff = IoCutoff::arm(connection.stream().as_fd(), deadline.remaining())
            .map_err(|_| ControlError::SendFailed)?;
        connection
            .grab_server()
            .map_err(|_| ControlError::SendFailed)?
            .check()
            .map_err(|_| ControlError::SendFailed)?;
        Ok(Self {
            connection,
            _cutoff: cutoff,
        })
    }
}

impl Drop for ServerGrab<'_> {
    fn drop(&mut self) {
        let _ = self.connection.ungrab_server();
        let _ = self.connection.flush();
    }
}

pub(in crate::system::x11) struct OwnedWindow<'a> {
    pub(in crate::system::x11) connection: &'a RustConnection,
    pub(in crate::system::x11) window: u32,
    pub(in crate::system::x11) pid_atom: Atom,
    pub(in crate::system::x11) owner: &'a agent_desktop_core::ProcessIdentity,
}

impl OwnedWindow<'_> {
    pub(in crate::system::x11) fn run<T>(
        &self,
        deadline: Deadline,
        operation: impl FnOnce() -> Result<T, ControlError>,
    ) -> Result<T, ControlError> {
        let _grab = ServerGrab::acquire(self.connection, deadline)?;
        let target = self.owner;
        let current = super::pid_of(self.connection, self.window, self.pid_atom);
        if current != Some(target.pid.get())
            || liveness::identity(target.pid.get(), &target.instance) != Identity::Same
        {
            return Err(ControlError::StaleWindow);
        }
        operation()
    }
}
