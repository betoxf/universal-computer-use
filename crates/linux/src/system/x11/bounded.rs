use std::cell::RefCell;
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use agent_desktop_core::Deadline;
use x11rb::errors::ConnectError;
use x11rb::reexports::x11rb_protocol::{
    parse_display::{ConnectAddress, ParsedDisplay, parse_display},
    xauth::get_auth,
};
use x11rb::rust_connection::{DefaultStream, RustConnection};

use super::reader_pool::{Deferred, Permit, ReaderPool};

type Sockets = Arc<Mutex<(bool, Vec<UnixStream>)>>;

thread_local! {
    static CURRENT: RefCell<Option<Sockets>> = const { RefCell::new(None) };
}

fn register(stream: &impl AsFd) -> std::io::Result<()> {
    CURRENT.with_borrow(|current| {
        if let Some(current) = current {
            let socket = UnixStream::from(stream.as_fd().try_clone_to_owned()?);
            let mut state = current.lock().unwrap_or_else(|error| error.into_inner());
            if state.0 {
                socket.shutdown(Shutdown::Both)?;
            } else {
                state.1.push(socket);
            }
        }
        Ok(())
    })
}

fn cancellable<T>(
    work: impl std::future::Future<Output = std::io::Result<T>>,
) -> std::io::Result<T> {
    if CURRENT.with_borrow(|current| current.is_none()) {
        return async_io::block_on(work);
    }
    let (shutdown, wake) = UnixStream::pair()?;
    register(&shutdown)?;
    drop(shutdown);
    let wake = async_io::Async::new(wake)?;
    async_io::block_on(futures_lite::future::or(work, async {
        wake.readable().await?;
        Err(std::io::Error::from(std::io::ErrorKind::Interrupted))
    }))
}

enum ResolvedAddress {
    Socket(PathBuf),
    Tcp(SocketAddr),
    Unresolved {
        kind: std::io::ErrorKind,
        message: String,
    },
    Unsupported,
}

fn resolve_into(
    address: &ConnectAddress<'_>,
    resolve: &mut impl FnMut(&str, u16) -> std::io::Result<Vec<SocketAddr>>,
    targets: &mut Vec<ResolvedAddress>,
) {
    match address {
        ConnectAddress::Socket(path) => targets.push(ResolvedAddress::Socket(PathBuf::from(path))),
        ConnectAddress::Hostname(host, port) => {
            let resolved = resolve(host, *port).and_then(|addresses| {
                if addresses.is_empty() {
                    Err(std::io::Error::from(std::io::ErrorKind::AddrNotAvailable))
                } else {
                    Ok(addresses)
                }
            });
            match resolved {
                Ok(addresses) => targets.extend(addresses.into_iter().map(ResolvedAddress::Tcp)),
                Err(error) => targets.push(ResolvedAddress::Unresolved {
                    kind: error.kind(),
                    message: error.to_string(),
                }),
            }
        }
        _ => targets.push(ResolvedAddress::Unsupported),
    }
}

/// Resolves every address the display names, once, before any socket exists,
/// so a reset retry never repeats hostname resolution.
fn resolve_targets(
    parsed: &ParsedDisplay,
    resolve: &mut impl FnMut(&str, u16) -> std::io::Result<Vec<SocketAddr>>,
) -> Vec<ResolvedAddress> {
    let mut targets = Vec::new();
    for address in parsed.connect_instruction() {
        resolve_into(&address, resolve, &mut targets);
    }
    targets
}

fn open_resolved(
    target: &ResolvedAddress,
) -> std::io::Result<(
    DefaultStream,
    (x11rb::reexports::x11rb_protocol::xauth::Family, Vec<u8>),
)> {
    match target {
        ResolvedAddress::Socket(path) => {
            let stream = cancellable(async_io::Async::<UnixStream>::connect(path))?.into_inner()?;
            DefaultStream::from_unix_stream(stream)
        }
        ResolvedAddress::Tcp(address) => {
            let stream =
                cancellable(async_io::Async::<TcpStream>::connect(*address))?.into_inner()?;
            DefaultStream::from_tcp_stream(stream)
        }
        ResolvedAddress::Unresolved { kind, message } => {
            Err(std::io::Error::new(*kind, message.clone()))
        }
        ResolvedAddress::Unsupported => Err(std::io::Error::from(std::io::ErrorKind::Unsupported)),
    }
}

const RESET_RETRY_ATTEMPTS: u32 = 4;
const RESET_RETRY_PAUSE: Duration = Duration::from_millis(20);

/// Whether the caller already gave up on this read, which shuts its registered
/// sockets down and makes every further attempt pointless.
fn is_cancelled() -> bool {
    CURRENT.with_borrow(|current| {
        current.as_ref().is_some_and(|state| {
            state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0
        })
    })
}

/// A handshake the display server reset: a server that has just dropped its
/// last client reinitialises, closing the connections that arrive meanwhile.
/// The next attempt reaches the reinitialised server.
fn is_server_reset(error: &ConnectError) -> bool {
    matches!(
        error,
        ConnectError::IoError(io)
            if matches!(
                io.kind(),
                std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::UnexpectedEof
                    | std::io::ErrorKind::BrokenPipe
            )
    )
}

/// Waits `total` in short steps, stopping early when the caller cancels.
fn pause_unless_cancelled(total: Duration) -> bool {
    const STEP: Duration = Duration::from_millis(1);
    let started = Instant::now();
    loop {
        if is_cancelled() {
            return false;
        }
        let elapsed = started.elapsed();
        if elapsed >= total {
            return true;
        }
        thread::sleep(STEP.min(total - elapsed));
    }
}

fn attempt_with_reset_retry<T>(
    mut attempt: impl FnMut() -> Result<T, ConnectError>,
    pause: Duration,
) -> Result<T, ConnectError> {
    let mut remaining = RESET_RETRY_ATTEMPTS;
    loop {
        let error = match attempt() {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };
        remaining -= 1;
        if remaining == 0
            || !is_server_reset(&error)
            || is_cancelled()
            || !pause_unless_cancelled(pause)
        {
            return Err(error);
        }
    }
}

/// Registers the transport before the setup handshake, which can itself
/// block when a listening display server never sends its setup reply. A
/// handshake a resetting display server dropped is retried, because that
/// server answers again once it is done reinitialising. The display is
/// resolved before the first attempt, so no retry repeats hostname resolution.
pub(crate) fn connect(display: &str) -> Result<(RustConnection, usize), ConnectError> {
    connect_noting(display, || {
        crate::system::display::session_capabilities::SessionCapabilities::current()
            .forget_x11_answer()
    })
}

pub(super) fn connect_noting(
    display: &str,
    lost: impl FnOnce(),
) -> Result<(RustConnection, usize), ConnectError> {
    let result = connect_with(display, |host, port| {
        (host, port).to_socket_addrs().map(Iterator::collect)
    });
    if matches!(result, Err(ConnectError::IoError(_))) {
        lost();
    }
    result
}

fn connect_with(
    display: &str,
    mut resolve: impl FnMut(&str, u16) -> std::io::Result<Vec<SocketAddr>>,
) -> Result<(RustConnection, usize), ConnectError> {
    let parsed = parse_display(Some(display))?;
    let targets = resolve_targets(&parsed, &mut resolve);
    attempt_with_reset_retry(
        || connect_resolved(&targets, usize::from(parsed.screen), parsed.display),
        RESET_RETRY_PAUSE,
    )
}

fn connect_resolved(
    targets: &[ResolvedAddress],
    screen: usize,
    display: u16,
) -> Result<(RustConnection, usize), ConnectError> {
    let mut last = None;
    for target in targets {
        let (stream, (family, name)) = match open_resolved(target) {
            Ok(connected) => connected,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {
                return Err(ConnectError::IoError(error));
            }
            Err(error) => {
                last = Some(error);
                continue;
            }
        };
        register(&stream)?;
        let (auth_name, auth_data) = get_auth(family, &name, display)
            .unwrap_or(None)
            .unwrap_or_default();
        let connection =
            RustConnection::connect_to_stream_with_auth_info(stream, screen, auth_name, auth_data)?;
        return Ok((connection, screen));
    }
    Err(last
        .map(ConnectError::IoError)
        .unwrap_or(ConnectError::InvalidScreen))
}

/// A display-server read running on its own thread: X11 property and RandR
/// replies are synchronous round trips to a display server that cannot be
/// allowed to stall the caller, so the caller bounds every read by
/// `Deadline`.
pub(crate) struct PendingRead<T> {
    receiver: Option<Receiver<T>>,
    worker: Option<thread::JoinHandle<()>>,
    sockets: Sockets,
    deferred: Option<Deferred<T>>,
}

impl ReaderPool {
    fn start<T: Send + 'static>(
        &'static self,
        read: impl FnOnce() -> T + Send + 'static,
    ) -> PendingRead<T> {
        let mut pending = PendingRead {
            receiver: None,
            worker: None,
            sockets: Arc::new(Mutex::new((false, Vec::new()))),
            deferred: None,
        };
        match self.try_acquire() {
            Some(permit) => pending.launch(permit, Box::new(read)),
            None => pending.deferred = Some((self, Box::new(read))),
        }
        pending
    }
}

/// Limits even workers blocked in DNS/NSS before a cancellable socket exists.
/// The worker owns its permit until exit, including after caller timeout.
static READERS: ReaderPool = ReaderPool::new(16);

/// Starts a bounded read; saturation or spawn failure returns an absent answer.
pub(crate) fn start<T: Send + 'static>(
    read: impl FnOnce() -> T + Send + 'static,
) -> PendingRead<T> {
    READERS.start(read)
}

impl<T: Send + 'static> PendingRead<T> {
    fn launch(&mut self, permit: Permit, read: Box<dyn FnOnce() -> T + Send>) {
        let (sender, receiver) = channel();
        let registered = self.sockets.clone();
        let worker = thread::Builder::new()
            .name("x11-read".to_owned())
            .spawn(move || {
                let _permit = permit;
                let masked = unsafe {
                    let mut signals = std::mem::zeroed();
                    libc::sigemptyset(&mut signals);
                    libc::sigaddset(&mut signals, libc::SIGPIPE);
                    libc::pthread_sigmask(libc::SIG_BLOCK, &signals, std::ptr::null_mut())
                };
                if masked != 0 {
                    return;
                }
                CURRENT.with_borrow_mut(|current| *current = Some(registered));
                let _ = sender.send(read());
                CURRENT.with_borrow_mut(|current| *current = None);
            })
            .ok();
        if worker.is_some() {
            self.receiver = Some(receiver);
        }
        self.worker = worker;
    }

    /// The answer, or `None` when the deadline passes first, the thread
    /// panicked, or the thread was never spawned. A read queued behind a full
    /// pool waits for a permit until the deadline and then runs, so reads
    /// beyond the limit are delayed instead of discarded.
    pub(crate) fn finish(mut self, deadline: Deadline) -> Option<T> {
        if self.receiver.is_none()
            && let Some((pool, read)) = self.deferred.take()
            && let Some(permit) = pool.wait_for_permit(deadline)
        {
            self.launch(permit, read);
        }
        let answer = self
            .receiver
            .take()
            .and_then(|receiver| receiver.recv_timeout(deadline.remaining()).ok());
        if answer.is_some() {
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
            self.sockets
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .1
                .clear();
        }
        answer
    }
}

impl<T> Drop for PendingRead<T> {
    fn drop(&mut self) {
        let registered = {
            let mut state = self
                .sockets
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            state.0 = true;
            let registered = !state.1.is_empty();
            for socket in state.1.drain(..) {
                let _ = socket.shutdown(Shutdown::Both);
            }
            registered
        };
        if registered && let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
#[path = "bounded_tests.rs"]
mod tests;
