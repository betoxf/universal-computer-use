use agent_desktop_core::{Deadline, ProcessIdentity};
use x11rb::errors::ReplyError;
use x11rb::protocol::xproto::{Atom, ClientMessageEvent, ConnectionExt, EventMask};
use x11rb::rust_connection::RustConnection;

use super::ActivateError;
use super::activate::OwnedWindow;
use super::activate::{
    FORMAT_LONGS, MessageData, activate, close, iconify, maximize, move_resize, restack_below,
};
use super::activate::{request_via, server_time};
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::x11::control::ControlError;
use crate::system::x11::protocol::{atoms, connect, x11_display};
use crate::system::x11::stacking::bounded;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WindowWrite {
    MoveResize {
        x: Option<i32>,
        y: Option<i32>,
        width: Option<u32>,
        height: Option<u32>,
    },
    Iconify,
    SetMaximized(bool),
}

/// A request connected, checked against a live window and built, but not yet
/// sent: a worker that outlives its deadline holds this and sends nothing.
struct Ready {
    connection: RustConnection,
    root: u32,
    event: ClientMessageEvent,
    owner: (ProcessIdentity, Atom),
}

fn names_of(write: &WindowWrite) -> &'static [&'static [u8]] {
    match write {
        WindowWrite::MoveResize { .. } => &[b"_NET_MOVERESIZE_WINDOW"],
        WindowWrite::Iconify => &[b"WM_CHANGE_STATE"],
        WindowWrite::SetMaximized(_) => &[
            b"_NET_WM_STATE",
            b"_NET_WM_STATE_MAXIMIZED_VERT",
            b"_NET_WM_STATE_MAXIMIZED_HORZ",
        ],
    }
}

fn data_of(write: &WindowWrite, atoms: &[Atom]) -> Option<MessageData> {
    match (write, atoms) {
        (
            WindowWrite::MoveResize {
                x,
                y,
                width,
                height,
            },
            [_],
        ) => Some(move_resize(*x, *y, *width, *height)),
        (WindowWrite::Iconify, [_]) => Some(iconify()),
        (WindowWrite::SetMaximized(on), [_, vertical, horizontal]) => {
            Some(maximize(*on, *vertical, *horizontal))
        }
        _ => None,
    }
}

/// The client message that carries `write` to `window`.
fn event_of(window: u32, write: &WindowWrite, atoms: &[Atom]) -> Option<ClientMessageEvent> {
    let kind = *atoms.first()?;
    Some(message(window, kind, data_of(write, atoms)?))
}

fn classify(error: ReplyError) -> ControlError {
    match error {
        ReplyError::X11Error(_) => ControlError::BadWindow,
        ReplyError::ConnectionError(_) => ControlError::SendFailed,
    }
}

fn live(connection: &RustConnection, window: u32) -> Result<(), ControlError> {
    let cookie = connection
        .get_window_attributes(window)
        .map_err(|_| ControlError::SendFailed)?;
    cookie.reply().map(|_| ()).map_err(classify)
}

type Prepared = Result<Result<Ready, ControlError>, ActivateError>;

fn prepare(
    display: Option<String>,
    window: u32,
    owner: ProcessIdentity,
    build: impl FnOnce(
        &RustConnection,
        u32,
        Deadline,
    ) -> Result<(ClientMessageEvent, Atom), ActivateError>
    + Send
    + 'static,
) -> impl FnOnce(Deadline) -> Prepared + Send + 'static {
    move |deadline| {
        let (connection, root) = connect(display.as_deref())?;
        if let Err(error) = live(&connection, window) {
            return Ok(Err(error));
        }
        let (event, pid_atom) = build(&connection, root, deadline)?;
        Ok(Ok(Ready {
            connection,
            root,
            event,
            owner: (owner, pid_atom),
        }))
    }
}

fn prepare_write(
    display: Option<String>,
    window: u32,
    write: WindowWrite,
    owner: ProcessIdentity,
) -> impl FnOnce(Deadline) -> Prepared + Send + 'static {
    prepare(display, window, owner, move |connection, _, _| {
        let interned = atoms(connection, names_of(&write)).ok_or(ActivateError::SendFailed)?;
        let event = event_of(window, &write, &interned).ok_or(ActivateError::SendFailed)?;
        Ok((event, single(connection, b"_NET_WM_PID")?))
    })
}

fn prepare_close(
    display: Option<String>,
    window: u32,
    owner: ProcessIdentity,
) -> impl FnOnce(Deadline) -> Prepared + Send + 'static {
    prepare(display, window, owner, move |connection, root, deadline| {
        let kind = single(connection, b"_NET_CLOSE_WINDOW")?;
        let pid_atom = single(connection, b"_NET_WM_PID")?;
        let stamp = server_time(connection, root, deadline).ok_or(ActivateError::SendFailed)?;
        Ok((message(window, kind, close(stamp)), pid_atom))
    })
}

/// Runs `send` on a thread the deadline can abandon: a round trip to a server
/// that stopped answering cannot be interrupted. Nothing is written once the
/// deadline has passed, and a send that was started and never confirmed is
/// uncertain, not failed.
fn within_deadline<P: Send + 'static>(
    deadline: Deadline,
    ready: P,
    send: impl FnOnce(P) -> Result<(), ControlError> + Send + 'static,
) -> Result<(), ControlError> {
    bounded(deadline, Err(ControlError::SendFailed), move || {
        if deadline.is_expired() {
            return Err(ControlError::TimedOut);
        }
        send(ready)
    })
}

fn emit_within(deadline: Deadline) -> impl FnOnce(Ready) -> Result<(), ControlError> {
    move |ready| within_deadline(deadline, ready, move |ready| emit(ready, deadline))
}

fn emit(ready: Ready, deadline: Deadline) -> Result<(), ControlError> {
    let (owner, atom) = &ready.owner;
    OwnedWindow {
        connection: &ready.connection,
        window: ready.event.window,
        pid_atom: *atom,
        owner,
    }
    .run(deadline, || emit_event(&ready, deadline))
}

fn emit_event(ready: &Ready, deadline: Deadline) -> Result<(), ControlError> {
    if deadline.is_expired() {
        return Err(ControlError::TimedOut);
    }
    let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
    ready
        .connection
        .send_event(false, ready.root, mask, ready.event)
        .map_err(|_| ControlError::SendFailed)?
        .check()
        .map_err(classify)
}

/// Prepares under `deadline` and sends from this thread only: a window
/// manager that stopped answering costs the budget and no request is written
/// after the caller was told it failed.
pub(in crate::system::x11) fn deliver<P: Send + 'static>(
    deadline: Deadline,
    prepare: impl FnOnce(Deadline) -> Result<Result<P, ControlError>, ActivateError> + Send + 'static,
    send: impl FnOnce(P) -> Result<(), ControlError>,
) -> Result<(), ControlError> {
    let mut outcome = Err(ControlError::SendFailed);
    let prepared = request_via(deadline, prepare, |prepared| {
        outcome = prepared.and_then(send);
        Ok(())
    });
    match prepared {
        Ok(()) => outcome,
        Err(ActivateError::NoDisplay) => Err(ControlError::NoDisplay),
        Err(ActivateError::SendFailed) if deadline.is_expired() => Err(ControlError::TimedOut),
        Err(ActivateError::SendFailed) => Err(ControlError::SendFailed),
    }
}

/// Asks the window manager to apply `write` to `window`. A destroyed window
/// is `BadWindow`, where `wmctrl` answered success.
pub(crate) fn write_window(
    caps: &SessionCapabilities,
    window: u32,
    write: &WindowWrite,
    owner: &ProcessIdentity,
    deadline: Deadline,
) -> Result<(), ControlError> {
    crate::system::window::surface_share::forget_shared();
    deliver(
        deadline,
        prepare_write(x11_display(caps), window, write.clone(), owner.clone()),
        emit_within(deadline),
    )
}

fn prepare_restack(
    display: Option<String>,
    window: u32,
    sibling: u32,
    owner: ProcessIdentity,
) -> impl FnOnce(Deadline) -> Prepared + Send + 'static {
    prepare(display, window, owner, move |connection, _, _| {
        let kind = single(connection, b"_NET_RESTACK_WINDOW")?;
        let pid_atom = single(connection, b"_NET_WM_PID")?;
        Ok((message(window, kind, restack_below(sibling)), pid_atom))
    })
}

/// Asks the window manager to stack `window` directly below `sibling` without
/// activating it.
pub(crate) fn restack_window_below(
    caps: &SessionCapabilities,
    window: u32,
    sibling: u32,
    owner: &ProcessIdentity,
    deadline: Deadline,
) -> Result<(), ControlError> {
    crate::system::window::surface_share::forget_shared();
    deliver(
        deadline,
        prepare_restack(x11_display(caps), window, sibling, owner.clone()),
        emit_within(deadline),
    )
}

fn prepare_raise(
    display: Option<String>,
    window: u32,
    owner: ProcessIdentity,
    stamped: bool,
) -> impl FnOnce(Deadline) -> Prepared + Send + 'static {
    prepare(display, window, owner, move |connection, root, deadline| {
        let kind = single(connection, b"_NET_ACTIVE_WINDOW")?;
        let mut data = activate();
        if stamped {
            data[1] = server_time(connection, root, deadline).ok_or(ActivateError::SendFailed)?;
        }
        let pid_atom = single(connection, b"_NET_WM_PID")?;
        Ok((message(window, kind, data), pid_atom))
    })
}

fn single(connection: &RustConnection, name: &[u8]) -> Result<Atom, ActivateError> {
    atoms(connection, &[name])
        .and_then(|got| got.first().copied())
        .ok_or(ActivateError::SendFailed)
}

fn message(window: u32, kind: Atom, data: MessageData) -> ClientMessageEvent {
    ClientMessageEvent::new(FORMAT_LONGS, window, kind, data)
}

/// Activates a window while its owner is held under the server grab.
pub(crate) fn activate_window(
    caps: &SessionCapabilities,
    window: u32,
    owner: &ProcessIdentity,
    deadline: Deadline,
    stamped: bool,
) -> Result<(), ControlError> {
    crate::system::window::surface_share::forget_shared();
    deliver(
        deadline,
        prepare_raise(x11_display(caps), window, owner.clone(), stamped),
        emit_within(deadline),
    )
}

/// Asks the window manager to close `window`, the request `wmctrl -c` sends.
pub(crate) fn close_window(
    caps: &SessionCapabilities,
    window: u32,
    pid: u32,
    instance: &str,
    deadline: Deadline,
) -> Result<(), ControlError> {
    crate::system::window::surface_share::forget_shared();
    let owner = ProcessIdentity::new(pid, instance);
    deliver(
        deadline,
        prepare_close(x11_display(caps), window, owner),
        emit_within(deadline),
    )
}

#[cfg(test)]
#[path = "control_send_tests.rs"]
mod tests;
