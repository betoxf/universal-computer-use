//! Where the renderer for one display and state root listens, the lock that
//! keeps it to one process, and the one-line JSON messages it exchanges.
//! Both files live in a directory only this user can enter: the user's
//! runtime directory when the session has one, the state root otherwise.
//!
//! The renderer holds accessibility rights, so what may reach it is narrow:
//! one method, `draw`, whose argument is a cursor overlay control; a peer that
//! is not this user running this very binary; a request of bounded size that
//! arrives within a bounded time.
use std::ffi::OsString;
use std::fs::{self, DirBuilder};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use agent_desktop_core::{AdapterError, CursorOverlayControl, Deadline, ErrorCode, FileLock};
use serde_json::{Value, json};

const LOGIN_RUNTIME_ROOT: &str = "/run/user";
const MAX_SOCKET_PATH: usize = 107;
const MAX_LINE_BYTES: usize = 64 * 1024;
/// The method that plays a cursor overlay control.
pub(crate) const DRAW_METHOD: &str = "draw";
/// The method a capture sends before the grab: every window of the renderer
/// is unmapped until the release or the bound, whichever comes first.
pub(crate) const HOLD_METHOD: &str = "capture_hold";
/// The longest a hold may last, whatever bound the peer names.
pub(crate) const HOLD_CAP: Duration = Duration::from_secs(10);
/// The method a capture sends after the grab.
pub(crate) const RELEASE_METHOD: &str = "capture_release";
const DIRECTORY_MODE: u32 = 0o700;
const SOCKET_MODE: u32 = 0o600;
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Endpoint {
    pub(crate) socket: PathBuf,
    pub(crate) lock: PathBuf,
}

fn fnv64(parts: &[&[u8]]) -> u64 {
    parts
        .iter()
        .flat_map(|part| part.iter().chain(std::iter::once(&0)))
        .fold(FNV_OFFSET, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(FNV_PRIME)
        })
}

/// Whether `dir` is a directory, not a symlink to one, that `uid` owns and no
/// other user can enter, which is what a runtime directory this tool trusts
/// has to be.
pub(crate) fn private_directory(dir: &Path, uid: u32) -> bool {
    fs::symlink_metadata(dir).is_ok_and(|metadata| {
        metadata.is_dir() && metadata.uid() == uid && metadata.mode() & 0o077 == 0
    })
}

/// The runtime directory of this user's session: the one `named` names when
/// this user owns it and no other user can enter it, or else the login
/// manager's `<login_root>/<uid>` when this user owns that one. A process
/// started without `XDG_RUNTIME_DIR`, such as one run from cron or ssh, so
/// reaches the same renderer as the session that has it set.
pub(crate) fn runtime_directory(
    named: Option<OsString>,
    login_root: &Path,
    uid: u32,
) -> Option<PathBuf> {
    let named = named
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute() && private_directory(dir, uid));
    named.or_else(|| {
        let login = login_root.join(uid.to_string());
        private_directory(&login, uid).then_some(login)
    })
}

/// The display with its screen number preserved and its `unix` host stripped,
/// with an omitted screen normalized to `.0`, so `:0`, `:0.0` and `unix:0.0`
/// share one renderer while `:0.1` gets its own.
pub(crate) fn endpoint_display_key(display: &str) -> String {
    let (host, rest) = display.split_once(':').unwrap_or(("", display));
    let host = if host == "unix" { "" } else { host };
    let (number, screen) = rest.split_once('.').unwrap_or((rest, "0"));
    let screen = if screen.is_empty() { "0" } else { screen };
    format!("{host}:{number}.{screen}")
}

impl Endpoint {
    /// The endpoint for `display` as this process's environment names it.
    pub(crate) fn for_current(display: &str) -> Result<Self, AdapterError> {
        let state_root = agent_desktop_core::session::agent_desktop_dir().map_err(|error| {
            AdapterError::internal("The state root could not be resolved")
                .with_platform_detail(error.to_string())
        })?;
        let uid = rustix::process::getuid().as_raw();
        let runtime = runtime_directory(
            std::env::var_os("XDG_RUNTIME_DIR"),
            Path::new(LOGIN_RUNTIME_ROOT),
            uid,
        );
        Ok(Self::for_display(display, &state_root, runtime.as_deref()))
    }

    /// The endpoint of the renderer for `display` and `state_root`. The name
    /// is a hash of both, so two state roots on one display, or one state
    /// root on two displays, get separate renderers.
    pub(crate) fn for_display(display: &str, state_root: &Path, runtime: Option<&Path>) -> Self {
        let directory = match runtime {
            Some(runtime) => runtime.join("agent-desktop"),
            None => state_root.join("cursor"),
        };
        let display = endpoint_display_key(display);
        let name = format!(
            "cursor-{:016x}",
            fnv64(&[
                display.as_bytes(),
                state_root.as_os_str().as_encoded_bytes()
            ])
        );
        Self {
            socket: directory.join(format!("{name}.sock")),
            lock: directory.join(format!("{name}.lock")),
        }
    }

    /// Creates the endpoint's directory with mode 0700, checks that the
    /// socket path fits a socket address, and refuses a directory that is
    /// not a real directory owned by this user with mode 0700.
    pub(crate) fn prepare(&self) -> io::Result<()> {
        if self.socket.as_os_str().len() > MAX_SOCKET_PATH {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the cursor socket path is too long for a socket address",
            ));
        }
        let directory = self.socket.parent().ok_or(io::ErrorKind::InvalidInput)?;
        DirBuilder::new()
            .recursive(true)
            .mode(DIRECTORY_MODE)
            .create(directory)?;
        let own = rustix::process::geteuid().as_raw();
        check_private(&fs::symlink_metadata(directory)?, own, DIRECTORY_MODE, true)
    }

    /// Narrows the bound socket to this user and checks that it is one.
    pub(crate) fn seal_socket(&self) -> io::Result<()> {
        fs::set_permissions(&self.socket, fs::Permissions::from_mode(SOCKET_MODE))?;
        let own = rustix::process::geteuid().as_raw();
        check_private(
            &fs::symlink_metadata(&self.socket)?,
            own,
            SOCKET_MODE,
            false,
        )
    }

    /// Takes the renderer lock, waiting up to `wait_ms` for an exiting
    /// renderer to let go. `None` means another renderer still holds it.
    pub(crate) fn take_lock(&self, wait_ms: u64) -> Result<Option<FileLock>, AdapterError> {
        let deadline = Deadline::detached_after(wait_ms)?;
        match FileLock::acquire(&self.lock, deadline, "cursor renderer") {
            Ok(lock) => Ok(Some(lock)),
            Err(error) if error.code == ErrorCode::Timeout => Ok(None),
            Err(error) => Err(error),
        }
    }
}

fn check_private(metadata: &fs::Metadata, own: u32, mode: u32, directory: bool) -> io::Result<()> {
    let kind_ok = if directory {
        metadata.file_type().is_dir()
    } else {
        metadata.file_type().is_socket()
    };
    if kind_ok && metadata.uid() == own && metadata.mode() & 0o777 == mode {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "the cursor endpoint is not private to this user",
    ))
}

/// Reads one line of JSON of at most `MAX_LINE_BYTES`, all of it within
/// `within`. A line that is too long, a stream that ends before the newline
/// and a peer that sends slowly are errors.
pub(crate) fn read_line(stream: &UnixStream, within: Duration) -> io::Result<Value> {
    let end = Instant::now() + within;
    let mut line = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let left = end
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
            .ok_or(io::ErrorKind::TimedOut)?;
        stream.set_read_timeout(Some(left))?;
        let count = (&*stream).read(&mut chunk)?;
        if count == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let newline = chunk[..count].iter().position(|byte| *byte == b'\n');
        line.extend_from_slice(&chunk[..newline.unwrap_or(count)]);
        if line.len() > MAX_LINE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the request exceeds the size limit",
            ));
        }
        if newline.is_some() {
            break;
        }
    }
    serde_json::from_slice(&line).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// The request that asks the renderer to play `control`.
pub(crate) fn draw_request(control: &CursorOverlayControl) -> Result<Value, serde_json::Error> {
    Ok(json!({"method": DRAW_METHOD, "control": serde_json::to_value(control)?}))
}

/// What a peer asked of the renderer.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Request {
    Draw(Box<CursorOverlayControl>),
    Hold { bound: Duration },
    Release,
}

/// The request that holds every overlay window unmapped for at most `bound`.
pub(crate) fn hold_request(bound: Duration) -> Value {
    json!({"method": HOLD_METHOD, "bound_ms": u64::try_from(bound.as_millis()).unwrap_or(u64::MAX)})
}

pub(crate) fn release_request() -> Value {
    json!({"method": RELEASE_METHOD})
}

/// The request in a message, or why the renderer refuses it. Any method but
/// the three it serves is refused, and so is any field besides the ones the
/// method names.
pub(crate) fn parse_request(request: Value) -> Result<Request, String> {
    let Value::Object(mut fields) = request else {
        return Err("the request is not an object".to_owned());
    };
    let method = match fields.remove("method") {
        Some(Value::String(method)) => method,
        _ => return Err("unknown method; the renderer only draws and holds".to_owned()),
    };
    let parsed = match method.as_str() {
        DRAW_METHOD => {
            let control = fields
                .remove("control")
                .ok_or("the request has no control")?;
            Request::Draw(Box::new(
                serde_json::from_value(control).map_err(|fault| fault.to_string())?,
            ))
        }
        HOLD_METHOD => {
            let bound = fields
                .remove("bound_ms")
                .and_then(|bound| bound.as_u64())
                .ok_or("the hold has no bound")?;
            Request::Hold {
                bound: Duration::from_millis(bound),
            }
        }
        RELEASE_METHOD => Request::Release,
        _ => return Err("unknown method; the renderer only draws and holds".to_owned()),
    };
    if !fields.is_empty() {
        return Err("the request has fields the renderer does not know".to_owned());
    }
    Ok(parsed)
}

/// What a peer must be for the renderer to read its request: this user,
/// running the same executable as the renderer.
pub(crate) fn trusts(
    peer_uid: u32,
    own_uid: u32,
    peer_executable: Option<(u64, u64)>,
    own_executable: Option<(u64, u64)>,
) -> bool {
    peer_uid == own_uid && peer_executable.is_some() && peer_executable == own_executable
}

fn file_id(metadata: &fs::Metadata) -> (u64, u64) {
    (metadata.dev(), metadata.ino())
}

fn executable(process: &str) -> Option<(u64, u64)> {
    fs::metadata(format!("/proc/{process}/exe"))
        .ok()
        .map(|metadata| file_id(&metadata))
}

/// Whether the executable a process started from is no longer the file it
/// started from: the kernel marks a replaced image with `" (deleted)"`, and a
/// file that still exists under the same path answers another device and
/// inode. A path that no longer resolves is a replacement too.
pub(crate) fn binary_replaced(
    exe_path: Option<&Path>,
    startup_id: Option<(u64, u64)>,
    current_path_id: Option<(u64, u64)>,
) -> bool {
    let deleted = exe_path.is_some_and(|path| path.to_string_lossy().ends_with(" (deleted)"));
    deleted || (startup_id.is_some() && current_path_id != startup_id)
}

/// Whether this process's own executable was replaced or removed on disk,
/// measured against the identity it had when the renderer started. A package
/// upgrade renames a new file into place, so the running image keeps its own
/// inode while the path answers a different one.
pub(crate) fn own_executable_replaced(
    exe_path: Option<&Path>,
    startup_id: Option<(u64, u64)>,
) -> bool {
    let current = exe_path
        .and_then(|path| fs::metadata(path).ok())
        .map(|metadata| file_id(&metadata));
    let link = fs::read_link("/proc/self/exe").ok();
    binary_replaced(exe_path, startup_id, current)
        || binary_replaced(link.as_deref(), startup_id, current)
}

/// This process's own executable path and the file identity of the image it
/// runs, recorded when the renderer starts so a later upgrade is measurable.
/// The identity is the image itself, which stays readable after the path is
/// replaced.
pub(crate) fn own_executable() -> Option<(PathBuf, (u64, u64))> {
    let path = fs::read_link("/proc/self/exe").ok()?;
    let metadata = fs::metadata("/proc/self/exe").ok()?;
    Some((path, file_id(&metadata)))
}

/// The credentials the kernel recorded for the peer of `stream`, as
/// `(uid, pid)`.
fn peer_credentials(stream: &UnixStream) -> Option<(u32, u32)> {
    let credentials = rustix::net::sockopt::socket_peercred(stream).ok()?;
    let pid = u32::try_from(credentials.pid.as_raw_nonzero().get()).ok()?;
    Some((credentials.uid.as_raw(), pid))
}

/// Whether the peer of `stream` may be read: checked with `SO_PEERCRED`
/// before any byte of its request.
pub(crate) fn peer_is_trusted(stream: &UnixStream) -> bool {
    let Some((uid, pid)) = peer_credentials(stream) else {
        return false;
    };
    trusts(
        uid,
        rustix::process::geteuid().as_raw(),
        executable(&pid.to_string()),
        executable("self"),
    )
}

pub(crate) fn write_line(mut stream: &UnixStream, message: &Value) -> io::Result<()> {
    let mut line = serde_json::to_vec(message).map_err(io::Error::other)?;
    line.push(b'\n');
    stream.write_all(&line)?;
    stream.flush()
}

#[cfg(test)]
#[path = "endpoint_tests.rs"]
mod tests;
