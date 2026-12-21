//! The one Wayland connect of the adapter, and the record of the globals a
//! compositor advertises. Properties: a compositor that accepts the socket and
//! never answers is the silent cause within the deadline; a missing socket, a
//! refused connection and a broken stream are "no answer"; a global removed
//! while the connection lives marks the record invalid, so the caller starts a
//! new epoch.
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_desktop_core::{AdapterError, Deadline};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::net::sockopt;
use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType, connect, socket_with};
use wayland_client::backend::WaylandError;
use wayland_client::protocol::wl_callback::{self, WlCallback};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle};

use super::display_error::{DisplayCause, display_cause_error};
use super::endpoint_socket;

/// One advertised global: its registry name, interface and version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Global {
    pub(crate) name: u32,
    pub(crate) interface: String,
    pub(crate) version: u32,
}

/// The globals a compositor advertises. Removing an advertised global marks
/// the record invalid for good.
#[derive(Debug, Default)]
pub(crate) struct RegistryRecord {
    globals: Vec<Global>,
    invalid: bool,
    synced: bool,
}

impl RegistryRecord {
    pub(crate) fn apply(&mut self, event: wl_registry::Event) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => self.globals.push(Global {
                name,
                interface,
                version,
            }),
            wl_registry::Event::GlobalRemove { name } => {
                let before = self.globals.len();
                self.globals.retain(|global| global.name != name);
                self.invalid |= self.globals.len() != before;
            }
            _ => {}
        }
    }

    pub(crate) fn finish_sync(&mut self, event: wl_callback::Event) {
        if let wl_callback::Event::Done { .. } = event {
            self.synced = true;
        }
    }

    pub(crate) fn is_valid(&self) -> bool {
        !self.invalid
    }

    pub(crate) fn invalidate(&mut self) {
        self.invalid = true;
    }

    pub(crate) fn version_of(&self, interface: &str) -> Option<u32> {
        self.advertised(interface)
            .first()
            .map(|&(_, version)| version)
    }

    pub(crate) fn advertised(&self, interface: &str) -> Vec<(u32, u32)> {
        self.globals
            .iter()
            .filter(|global| global.interface == interface)
            .map(|global| (global.name, global.version))
            .collect()
    }
}

/// A dispatch state that keeps the registry record, so one connection serves
/// every reader.
pub(crate) trait HoldsRegistry:
    Dispatch<WlRegistry, ()> + Dispatch<WlCallback, ()> + Sized + 'static
{
    fn record(&mut self) -> &mut RegistryRecord;
}

/// A connected compositor stream with its event queue and registry object.
pub(crate) struct Link<S: HoldsRegistry> {
    connection: Connection,
    queue: EventQueue<S>,
    registry: WlRegistry,
}

fn silent() -> AdapterError {
    display_cause_error(&DisplayCause::Silent)
}

fn would_block(error: &WaylandError) -> bool {
    matches!(error, WaylandError::Io(io) if io.kind() == std::io::ErrorKind::WouldBlock)
}

fn wait_for(
    fd: BorrowedFd<'_>,
    flags: PollFlags,
    deadline: Deadline,
) -> Result<bool, AdapterError> {
    loop {
        deadline.ensure_remaining().map_err(|_| silent())?;
        let remaining = deadline.remaining() + Duration::from_millis(1);
        let timeout = Timespec {
            tv_sec: i64::try_from(remaining.as_secs()).unwrap_or(i64::MAX),
            tv_nsec: i64::from(remaining.subsec_nanos()),
        };
        match poll(&mut [PollFd::new(&fd, flags)], Some(&timeout)) {
            Ok(0) => return Err(silent()),
            Ok(_) => return Ok(true),
            Err(Errno::INTR) => {}
            Err(_) => return Ok(false),
        }
    }
}

/// Connects to `path` without blocking past `deadline`. `Ok(None)` is a path
/// that is not a socket file reached through directories a session may use, a
/// socket nobody listens on, or a connection the kernel refused; the deadline
/// running out is the silent cause. The connection is made through the
/// descriptor of the socket that was verified, so another file cannot be put in
/// its place between the check and the connect.
pub(crate) fn connect_bounded(
    path: &Path,
    deadline: Deadline,
) -> Result<Option<UnixStream>, AdapterError> {
    let Some(verified) = endpoint_socket::open_socket(path) else {
        return Ok(None);
    };
    let bound = PathBuf::from(format!("/proc/self/fd/{}", verified.as_raw_fd()));
    let Ok(address) = SocketAddrUnix::new(&bound) else {
        return Ok(None);
    };
    let Ok(socket) = socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::NONBLOCK | SocketFlags::CLOEXEC,
        None,
    ) else {
        return Ok(None);
    };
    match connect(&socket, &address) {
        Ok(()) => {}
        Err(Errno::INPROGRESS | Errno::AGAIN) => {
            if !wait_for(socket.as_fd(), PollFlags::OUT, deadline)? {
                return Ok(None);
            }
            if !matches!(sockopt::socket_error(&socket), Ok(Ok(()))) {
                return Ok(None);
            }
        }
        Err(_) => return Ok(None),
    }
    Ok(Some(UnixStream::from(socket)))
}

/// The pid the kernel attests at the other end of `path`: the process that
/// accepts connections on that exact socket file. `None` is a path that names
/// no socket file, or a socket nobody answers at.
pub(crate) fn socket_peer_pid(path: &Path, deadline: Deadline) -> Option<u32> {
    let stream = connect_bounded(path, deadline).ok().flatten()?;
    endpoint_socket::attested_pid(&stream)
}

/// Opens the registry over `path`, or `None` where nothing answers there.
pub(crate) fn open<S: HoldsRegistry>(
    path: &Path,
    deadline: Deadline,
) -> Result<Option<Link<S>>, AdapterError> {
    Ok(connect_bounded(path, deadline)?.and_then(open_stream))
}

pub(crate) fn open_stream<S: HoldsRegistry>(stream: UnixStream) -> Option<Link<S>> {
    stream.set_nonblocking(true).ok()?;
    let connection = Connection::from_socket(stream).ok()?;
    let queue = connection.new_event_queue::<S>();
    let registry = connection.display().get_registry(&queue.handle(), ());
    Some(Link {
        connection,
        queue,
        registry,
    })
}

impl<S: HoldsRegistry> Link<S> {
    pub(crate) fn handle(&self) -> QueueHandle<S> {
        self.queue.handle()
    }

    pub(crate) fn registry(&self) -> &WlRegistry {
        &self.registry
    }

    pub(crate) fn connection_fd(&self) -> BorrowedFd<'_> {
        self.connection.as_fd()
    }

    /// One sync round trip. `Ok(false)` is a connection that broke.
    pub(crate) fn roundtrip(
        &mut self,
        state: &mut S,
        deadline: Deadline,
    ) -> Result<bool, AdapterError> {
        state.record().synced = false;
        let _callback = self.connection.display().sync(&self.queue.handle(), ());
        loop {
            if self.queue.dispatch_pending(state).is_err() {
                return Ok(false);
            }
            if state.record().synced {
                return Ok(true);
            }
            if self
                .connection
                .flush()
                .is_err_and(|error| !would_block(&error))
            {
                return Ok(false);
            }
            let Some(guard) = self.queue.prepare_read() else {
                continue;
            };
            if !wait_for(guard.connection_fd(), PollFlags::IN, deadline)? {
                return Ok(false);
            }
            if guard.read().is_err_and(|error| !would_block(&error)) {
                return Ok(false);
            }
        }
    }

    /// Dispatches until `done` holds. `Ok(false)` is a deadline that ran out
    /// first; a broken stream is an error.
    pub(crate) fn wait(
        &mut self,
        state: &mut S,
        deadline: Deadline,
        done: impl Fn(&S) -> bool,
    ) -> Result<bool, AdapterError> {
        let broken = |error: &dyn std::fmt::Display| {
            AdapterError::internal(format!("The Wayland stream failed: {error}"))
        };
        loop {
            self.queue.dispatch_pending(state).map_err(|e| broken(&e))?;
            if done(state) {
                return Ok(true);
            }
            if deadline.is_expired() {
                return Ok(false);
            }
            self.flush()?;
            let Some(guard) = self.queue.prepare_read() else {
                continue;
            };
            let left = deadline.remaining();
            let timeout = Timespec {
                tv_sec: i64::try_from(left.as_secs()).unwrap_or(i64::MAX),
                tv_nsec: i64::from(left.subsec_nanos()),
            };
            let polled = poll(
                &mut [PollFd::new(&guard.connection_fd(), PollFlags::IN)],
                Some(&timeout),
            );
            if matches!(polled, Ok(ready) if ready > 0) {
                if let Err(error) = guard.read() {
                    if !would_block(&error) {
                        return Err(broken(&error));
                    }
                }
            }
        }
    }

    pub(crate) fn flush(&self) -> Result<(), AdapterError> {
        match self.connection.flush() {
            Err(error) if !would_block(&error) => Err(AdapterError::internal(format!(
                "The Wayland stream failed: {error}"
            ))),
            _ => Ok(()),
        }
    }

    /// Takes in the events already waiting on the stream without blocking.
    /// `false` is a connection that broke.
    pub(crate) fn drain(&mut self, state: &mut S) -> bool {
        if self.queue.dispatch_pending(state).is_err() {
            return false;
        }
        if let Some(guard) = self.queue.prepare_read()
            && guard.read().is_err_and(|error| !would_block(&error))
        {
            return false;
        }
        self.queue.dispatch_pending(state).is_ok()
    }
}

#[derive(Default)]
struct GlobalsOnly {
    record: RegistryRecord,
}

impl HoldsRegistry for GlobalsOnly {
    fn record(&mut self) -> &mut RegistryRecord {
        &mut self.record
    }
}

impl Dispatch<WlRegistry, ()> for GlobalsOnly {
    fn event(
        state: &mut Self,
        _: &WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.record.apply(event);
    }
}

impl Dispatch<WlCallback, ()> for GlobalsOnly {
    fn event(
        state: &mut Self,
        _: &WlCallback,
        event: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.record.finish_sync(event);
    }
}

struct Filled {
    link: Link<GlobalsOnly>,
    state: GlobalsOnly,
}

/// The globals of one compositor connection, read on first use and watched
/// from then on. A removed global or a broken stream makes `is_valid` false.
pub(crate) struct SessionGlobals {
    path: PathBuf,
    filled: Option<Filled>,
}

impl SessionGlobals {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self { path, filled: None }
    }

    /// The record, filled by the first call. `None` is a compositor that
    /// answers nothing usable; a silent one is the silent cause.
    pub(crate) fn read(
        &mut self,
        deadline: Deadline,
    ) -> Result<Option<&RegistryRecord>, AdapterError> {
        if self.filled.is_none() {
            let Some(mut link) = open::<GlobalsOnly>(&self.path, deadline)? else {
                return Ok(None);
            };
            let mut state = GlobalsOnly::default();
            if !link.roundtrip(&mut state, deadline)? {
                return Ok(None);
            }
            self.filled = Some(Filled { link, state });
        }
        let Some(filled) = self.filled.as_mut() else {
            return Ok(None);
        };
        if !filled.link.drain(&mut filled.state) {
            filled.state.record.invalidate();
        }
        Ok(Some(&filled.state.record))
    }
}

#[cfg(test)]
#[path = "wayland_registry_tests.rs"]
mod tests;
