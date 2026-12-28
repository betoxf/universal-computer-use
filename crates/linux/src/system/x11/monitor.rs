use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::x11::protocol::x11_display;
use crate::system::x11::{PendingRead, start};
use crate::tree::Extents;
use x11rb::connection::Connection;
use x11rb::errors::ConnectError;
use x11rb::protocol::randr::ConnectionExt as RandrExt;
use x11rb::protocol::xproto::ConnectionExt as XprotoExt;
use x11rb::rust_connection::RustConnection;

/// Why the monitor list could not be read, as far as the connection says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MonitorFault {
    /// The server answered and refused this client: a permanent condition.
    Denied(String),
    /// No server answered at the address the display names.
    Unreachable(String),
    /// A connection was made and its replies could not be used.
    Unreadable,
}

/// Maps a failed connect to the fault it shows.
pub(crate) fn fault_of_connect(error: &ConnectError) -> MonitorFault {
    match error {
        ConnectError::SetupAuthenticate(rejected) => {
            MonitorFault::Denied(String::from_utf8_lossy(&rejected.reason).trim().to_owned())
        }
        ConnectError::SetupFailed(rejected) => {
            MonitorFault::Denied(String::from_utf8_lossy(&rejected.reason).trim().to_owned())
        }
        ConnectError::IoError(io) => MonitorFault::Unreachable(io.to_string()),
        ConnectError::DisplayParsingError(_) | ConnectError::InvalidScreen => {
            MonitorFault::Unreachable(error.to_string())
        }
        _ => MonitorFault::Unreadable,
    }
}

#[cfg(test)]
#[path = "monitor_fault_tests.rs"]
mod monitor_fault_tests;

/// Reads the RandR monitor list off the display named by `DISPLAY`, one
/// connection per call, like the window-manager reader. A display that
/// cannot be connected or whose replies do not decode answers a fault: the
/// list is unavailable, never partially reported.
pub(crate) struct MonitorReader {
    display: Option<String>,
}

impl MonitorReader {
    pub(crate) fn new(caps: &SessionCapabilities) -> Self {
        Self {
            display: x11_display(caps),
        }
    }

    pub(crate) fn of(display: &str) -> Self {
        Self {
            display: Some(display.to_owned()),
        }
    }
}

fn output_name(
    connection: &RustConnection,
    output: x11rb::protocol::randr::Output,
) -> Option<String> {
    let info = connection
        .randr_get_output_info(output, 0)
        .ok()?
        .reply()
        .ok()?;
    String::from_utf8(info.name).ok()
}

fn monitors(display: &str) -> Result<Vec<X11Monitor>, MonitorFault> {
    let (connection, screen) =
        crate::system::x11::bounded::connect(display).map_err(|error| fault_of_connect(&error))?;
    read_monitors(&connection, screen).ok_or(MonitorFault::Unreadable)
}

fn read_monitors(connection: &RustConnection, screen: usize) -> Option<Vec<X11Monitor>> {
    let root = connection.setup().roots.get(screen)?.root;
    let reply = connection
        .randr_get_monitors(root, true)
        .ok()?
        .reply()
        .ok()?;
    let mut monitors = Vec::with_capacity(reply.monitors.len());
    for monitor in reply.monitors {
        let name = connection.get_atom_name(monitor.name).ok()?.reply().ok()?;
        let name = String::from_utf8(name.name).ok()?;
        let mut connectors = vec![name.clone()];
        for output in monitor.outputs {
            let Some(connector) = output_name(connection, output) else {
                continue;
            };
            if !connectors.contains(&connector) {
                connectors.push(connector);
            }
        }
        monitors.push(X11Monitor {
            name,
            connectors,
            bounds: Extents {
                x: i32::from(monitor.x),
                y: i32::from(monitor.y),
                width: i32::from(monitor.width),
                height: i32::from(monitor.height),
            },
            primary: monitor.primary,
        });
    }
    Some(monitors)
}

impl MonitorReader {
    pub(crate) fn start_read(self) -> PendingRead<Result<Vec<X11Monitor>, MonitorFault>> {
        start(move || self.read())
    }

    fn read(&self) -> Result<Vec<X11Monitor>, MonitorFault> {
        match self.display.clone() {
            Some(display) => monitors(&display),
            None => Err(MonitorFault::Unreadable),
        }
    }
}

/// One RandR monitor as the X server reports it: the monitor's own name, the
/// names of the outputs that drive it (the connectors Mutter names), its
/// screen-space bounds and whether it is the primary.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct X11Monitor {
    pub(crate) name: String,
    pub(crate) connectors: Vec<String>,
    pub(crate) bounds: Extents,
    pub(crate) primary: bool,
}
