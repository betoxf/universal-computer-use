//! What this session's endpoints answer. One record is built per endpoint epoch, and every route is chosen from it.

use std::ffi::OsString;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use agent_desktop_core::{AdapterError, Deadline};

pub(crate) use super::display_error::DisplayCause;
use super::display_error::display_cause_error;
use super::endpoint_socket;
use super::finished;
use super::session_generation::failure;
use super::session_services::{Facts, Service, ServiceMemo, read_live};
use crate::system::context::service_owner::PeerLocality;
use crate::system::shell::extension::ExtensionState;
use crate::system::x11::MonitorFault;

pub(crate) const DISPLAY_VARIABLE: &str = "DISPLAY";
pub(crate) const WAYLAND_VARIABLE: &str = "WAYLAND_DISPLAY";
pub(crate) const SESSION_ENDPOINT_VARIABLES: [&str; 5] = [
    DISPLAY_VARIABLE,
    WAYLAND_VARIABLE,
    "DBUS_SESSION_BUS_ADDRESS",
    "AT_SPI_BUS_ADDRESS",
    "XDG_RUNTIME_DIR",
];
const SANDBOX_GUEST_MARKER: &str = "AGENT_DESKTOP_SANDBOX_GUEST";

pub(crate) fn running_in_sandbox_guest() -> bool {
    std::env::var_os(SANDBOX_GUEST_MARKER).is_some_and(|value| value == "1")
}

const UNIX_TABLE: &str = "/proc/net/unix";
const X11_SOCKET_DIR: &str = "/tmp/.X11-unix";

/// The raw endpoint values and the identity of each endpoint socket file.
/// Equal scopes are one epoch. An empty value counts as unset (L13-2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EndpointScope {
    wayland_name: Option<String>,
    runtime_dir: Option<PathBuf>,
    display: Option<String>,
    session_bus: Option<OsString>,
    a11y_bus: Option<OsString>,
    xauthority: Option<OsString>,
    identity: Vec<(u64, u64, i64, i64)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DesktopTransport {
    Wayland(PathBuf),
    X11Native(String),
    BusOnly(DisplayCause),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reach {
    Connected,
    Missing,
    Refused,
}

pub(super) enum Endpoint<'a> {
    Wayland(&'a Path),
    X11(&'a str),
}

pub(crate) struct SessionCapabilities {
    generation: u64,
    scope: EndpointScope,
    desktop: DesktopTransport,
    xwayland: Option<String>,
    x11_answer: AtomicBool,
    services: ServiceMemo,
}

pub(super) struct Memo(Mutex<Option<Arc<SessionCapabilities>>>);

static MEMO: Memo = Memo(Mutex::new(None));

impl EndpointScope {
    pub(super) fn from_vars(get: &dyn Fn(&str) -> Option<OsString>) -> Self {
        let set = |name: &str| get(name).filter(|value| !value.is_empty());
        let text = |name: &str| set(name).and_then(|value| value.into_string().ok());
        let mut scope = Self {
            wayland_name: text("WAYLAND_DISPLAY"),
            runtime_dir: text("XDG_RUNTIME_DIR").map(PathBuf::from),
            display: text(DISPLAY_VARIABLE),
            session_bus: set("DBUS_SESSION_BUS_ADDRESS"),
            a11y_bus: set("AT_SPI_BUS_ADDRESS"),
            xauthority: set("XAUTHORITY"),
            identity: Vec::new(),
        };
        let files = [scope.wayland_socket(), scope.x11_socket()];
        scope.identity = files
            .into_iter()
            .flatten()
            .filter_map(|file| std::fs::symlink_metadata(file).ok())
            .map(|meta| (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()))
            .collect();
        scope
    }

    pub(crate) fn wayland_name(&self) -> Option<&str> {
        self.wayland_name.as_deref()
    }

    pub(crate) fn display(&self) -> Option<&str> {
        self.display.as_deref()
    }

    fn wayland_socket(&self) -> Option<PathBuf> {
        let name = self.wayland_name.as_deref()?;
        if name.starts_with('/') {
            return Some(PathBuf::from(name));
        }
        self.runtime_dir.as_ref().map(|dir| dir.join(name))
    }

    fn x11_socket(&self) -> Option<PathBuf> {
        let number = local_number(self.display.as_deref()?)?;
        Some(PathBuf::from(format!("{X11_SOCKET_DIR}/X{number}")))
    }
}

/// The display name every reader is given. A local name written with the
/// `unix` transport prefix (`unix:1`) is the same display as `:1`, but the
/// readers' connection parser takes `unix` for a host name.
pub(super) fn canonical_display(display: &str) -> String {
    match display.strip_prefix("unix") {
        Some(rest) if rest.starts_with(':') => rest.to_owned(),
        _ => display.to_owned(),
    }
}

/// Chooses the desktop transport from the scope and what answers, with no
/// connection. A reachable Wayland socket decides before X11 because an
/// Xwayland client still lives on a Wayland desktop.
pub(super) fn classify(
    scope: &EndpointScope,
    reach: &dyn Fn(Endpoint<'_>) -> Reach,
) -> DesktopTransport {
    let mut failures = Vec::new();
    if let Some(name) = scope.wayland_name() {
        let socket = scope.wayland_socket();
        let answer = socket
            .as_deref()
            .map_or(Reach::Missing, |path| reach(Endpoint::Wayland(path)));
        if let (Reach::Connected, Some(path)) = (answer, socket) {
            return DesktopTransport::Wayland(path);
        }
        failures.push(failure("WAYLAND_DISPLAY", name, answer));
    }
    if let Some(display) = scope.display() {
        let answer = reach(Endpoint::X11(display));
        if answer == Reach::Connected {
            return DesktopTransport::X11Native(canonical_display(display));
        }
        failures.push(failure("DISPLAY", display, answer));
    }
    let refused = failures.iter().any(|(refused, _)| *refused);
    let detail = failures
        .into_iter()
        .map(|(_, text)| text)
        .collect::<Vec<_>>()
        .join("; ");
    DesktopTransport::BusOnly(match (refused, detail.is_empty()) {
        (_, true) => DisplayCause::NotConfigured,
        (true, false) => DisplayCause::Refused { detail },
        (false, false) => DisplayCause::Missing { address: detail },
    })
}

impl Memo {
    pub(super) fn resolve(
        &self,
        scope: EndpointScope,
        reach: &dyn Fn(Endpoint<'_>) -> Reach,
    ) -> Arc<SessionCapabilities> {
        let mut slot = self.0.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(held) = slot.as_ref().filter(|held| held.scope == scope)
            && !matches!(&held.desktop, DesktopTransport::Wayland(p) if reach(Endpoint::Wayland(p)) != Reach::Connected)
        {
            return Arc::clone(held);
        }
        let built = Arc::new(SessionCapabilities::build(scope, reach));
        if !matches!(
            built.desktop,
            DesktopTransport::BusOnly(DisplayCause::Refused { .. })
        ) {
            *slot = Some(Arc::clone(&built));
        }
        built
    }
}

impl SessionCapabilities {
    pub(super) fn build(scope: EndpointScope, reach: &dyn Fn(Endpoint<'_>) -> Reach) -> Self {
        let desktop = classify(&scope, reach);
        let xwayland = match &desktop {
            DesktopTransport::Wayland(_) => scope.display().map(canonical_display),
            _ => None,
        };
        Self {
            generation: super::session_generation::next(),
            scope,
            desktop,
            xwayland,
            x11_answer: AtomicBool::new(false),
            services: ServiceMemo::new(),
        }
    }

    /// The record for the endpoints this process sees now. It is rebuilt
    /// only when an endpoint value or an endpoint socket file changes.
    pub(crate) fn current() -> Arc<Self> {
        let scope = EndpointScope::from_vars(&|name| std::env::var_os(name));
        MEMO.resolve(scope, &socket_reach)
    }

    #[cfg(test)]
    pub(crate) fn for_test(desktop: DesktopTransport, xwayland: Option<&str>) -> Self {
        Self {
            generation: super::session_generation::next(),
            scope: EndpointScope::from_vars(&|_| None),
            desktop,
            xwayland: xwayland.map(str::to_owned),
            x11_answer: AtomicBool::new(false),
            services: ServiceMemo::new(),
        }
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn scope(&self) -> &EndpointScope {
        &self.scope
    }

    pub(crate) fn desktop(&self) -> &DesktopTransport {
        &self.desktop
    }

    pub(crate) fn wayland_desktop(&self) -> bool {
        matches!(self.desktop, DesktopTransport::Wayland(_))
    }

    pub(crate) fn xwayland(&self) -> Option<&str> {
        self.xwayland.as_deref()
    }

    pub(crate) fn x11_control(&self) -> Option<&str> {
        match &self.desktop {
            DesktopTransport::X11Native(display) => Some(display),
            DesktopTransport::Wayland(_) => self.xwayland(),
            DesktopTransport::BusOnly(_) => None,
        }
    }

    /// Proves the X control endpoint completed its handshake and answered a
    /// read before an operation depends on its window or input evidence.
    pub(crate) fn require_x11(&self, deadline: Deadline) -> Result<&str, AdapterError> {
        let display = match &self.desktop {
            DesktopTransport::BusOnly(cause) => return Err(display_cause_error(cause)),
            _ => self.x11_control().ok_or_else(|| {
                crate::system::focus::focus_cause::refusal(
                    crate::system::focus::focus_cause::Cause::WaylandSession,
                )
            })?,
        };
        self.answer_x11(display, deadline)?;
        Ok(display)
    }

    fn answer_x11(&self, display: &str, deadline: Deadline) -> Result<(), AdapterError> {
        self.answer_x11_with(
            display,
            deadline,
            crate::system::x11::DisplayReader::reachable,
        )
    }

    pub(super) fn answer_x11_with(
        &self,
        display: &str,
        deadline: Deadline,
        probe: fn(&str) -> Result<(), MonitorFault>,
    ) -> Result<(), AdapterError> {
        if self.x11_answer.load(Ordering::Acquire) {
            return Ok(());
        }
        let name = display.to_owned();
        let pending = crate::system::x11::start(move || probe(&name));
        let answered = finished(display, pending.finish(deadline));
        if answered.is_ok() {
            self.x11_answer.store(true, Ordering::Release);
        }
        answered
    }

    /// Drops the proof that the X server answered, so the next use proves it again.
    pub(crate) fn forget_x11_answer(&self) {
        self.x11_answer.store(false, Ordering::Release);
    }
    /// Forwards `WAYLAND_DISPLAY` onto a spawned helper command when present.
    pub(crate) fn inherit_wayland(command: &mut std::process::Command) {
        if let Some(value) = std::env::var_os("WAYLAND_DISPLAY") {
            command.env("WAYLAND_DISPLAY", value);
        }
    }

    /// The facts of the wanted services only, each read once it is settled.
    pub(crate) fn facts_of(&self, wanted: &[Service], deadline: Deadline) -> Facts {
        self.services.read_of(wanted, &|service| {
            read_live(service, &self.desktop, deadline)
        })
    }

    /// The service facts of this epoch, each read once it is settled.
    pub(crate) fn facts(&self, deadline: Deadline) -> Facts {
        self.facts_of(&Service::ALL, deadline)
    }

    /// The GNOME Shell extension's state for this use; off Wayland it is never asked.
    pub(crate) fn extension(&self, deadline: Deadline) -> ExtensionState {
        crate::system::shell::extension::state(self, deadline)
    }
}

/// Classifies a socket file against the kernel listening table when complete.
pub(super) fn reach_from(
    table: &[u8],
    path: &Path,
    file_is_socket: bool,
    table_is_complete: bool,
) -> Reach {
    if !file_is_socket {
        return Reach::Missing;
    }
    if endpoint_socket::is_listening(table, path) || !table_is_complete {
        Reach::Connected
    } else {
        Reach::Refused
    }
}

/// Reads the kernel unix socket table as raw bytes.
pub(crate) fn unix_table() -> std::io::Result<Vec<u8>> {
    std::fs::read(UNIX_TABLE)
}

fn path_reach(path: &Path) -> Reach {
    let file_is_socket = endpoint_socket::open_socket(path).is_some();
    reach_from(
        &unix_table().unwrap_or_default(),
        path,
        file_is_socket,
        PeerLocality::table_is_complete(),
    )
}

/// The number of a local display name, without any screen suffix (`:1`,
/// `unix:1`). A name that carries a host is not local and is not probed.
pub(super) fn local_number(display: &str) -> Option<&str> {
    let rest = display.strip_prefix("unix").unwrap_or(display);
    let rest = rest.strip_prefix(':')?;
    let number = rest.split('.').next()?;
    (!number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())).then_some(number)
}

/// Probes an endpoint from the kernel unix socket table without connecting.
pub(super) fn socket_reach(endpoint: Endpoint<'_>) -> Reach {
    match endpoint {
        Endpoint::Wayland(socket) => path_reach(socket),
        Endpoint::X11(display) => match local_number(display) {
            Some(number) => path_reach(Path::new(&format!("{X11_SOCKET_DIR}/X{number}"))),
            None => Reach::Connected,
        },
    }
}

#[cfg(test)]
#[path = "session_capabilities_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "socket_reach_tests.rs"]
mod reach_tests;
