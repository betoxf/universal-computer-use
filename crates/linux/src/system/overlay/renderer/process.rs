//! The renderer as a process: the agent-desktop binary itself, started
//! detached with an allowlisted environment and null stdio, entered before
//! argument parsing so it never reaches the CLI.
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};

use agent_desktop_core::{AdapterError, ErrorCode};

use super::endpoint::Endpoint;
use super::lifecycle::{ServeEffect, ServeEvent, ServeState, step};
use super::serve::Server;
use super::stage::Stage;
use crate::input::clipboard::owner::owner_spawn_spec::{child_command, protect_lease_descriptor};
use crate::system::display::session_capabilities::DISPLAY_VARIABLE;

/// Marks a process started as the renderer. Its value is the protocol
/// generation, so a renderer from another build of the wire refuses to run.
const CHILD_MARKER: &str = "AGENT_DESKTOP_CURSOR_OVERLAY_CHILD";
const GENERATION: &str = "x11-3";
const CHILD_ARGUMENT: &str = "--cursor-overlay-child";
const DISPLAY_ENV: &str = "AGENT_DESKTOP_CURSOR_OVERLAY_DISPLAY";
const INHERITED: [&str; 6] = [
    "XAUTHORITY",
    "XDG_RUNTIME_DIR",
    "AGENT_DESKTOP_HOME",
    "HOME",
    "PATH",
    "LANG",
];
/// How long a renderer waits for the lock of one that is exiting.
const LOCK_WAIT_MS: u64 = 1_000;

static RENDERER_ENTRY: AtomicBool = AtomicBool::new(false);

fn failure(message: impl std::fmt::Display) -> AdapterError {
    AdapterError::new(
        ErrorCode::Internal,
        format!("The cursor renderer could not start: {message}"),
    )
}

/// `Some` when this process was started as the renderer. Records that the
/// process checked, which only the CLI does before it parses its arguments:
/// an FFI host or a test binary never does, so its image is never started as
/// a renderer. The file name proves nothing: npm installs the CLI behind a
/// link of another name.
pub(crate) fn entry_from_env() -> Option<Result<(), AdapterError>> {
    RENDERER_ENTRY.store(true, Ordering::Relaxed);
    if std::env::var(CHILD_MARKER).ok()? != GENERATION
        || std::env::args().nth(1).as_deref() != Some(CHILD_ARGUMENT)
    {
        return None;
    }
    Some(match std::env::var(DISPLAY_ENV) {
        Ok(display) => run(&display),
        Err(_) => Err(failure("no display was named")),
    })
}

/// The command that starts the renderer for `display`.
pub(crate) fn build_command(
    image: &Path,
    display: &str,
    parent_env: &dyn Fn(&str) -> Option<String>,
) -> Command {
    let mut command = child_command(image, &INHERITED, parent_env);
    command
        .arg(CHILD_ARGUMENT)
        .env(DISPLAY_VARIABLE, display)
        .env(CHILD_MARKER, GENERATION)
        .env(DISPLAY_ENV, display);
    command
}

/// The running binary, once this process has shown that it enters the
/// renderer.
fn image() -> Option<PathBuf> {
    RENDERER_ENTRY
        .load(Ordering::Relaxed)
        .then(|| std::env::current_exe().ok())
        .flatten()
}

/// Starts the renderer for `display` and returns it still running. `Ok(None)`
/// when this process cannot start it; the caller reaps the child however its
/// update ends.
pub(crate) fn start(display: &str) -> Result<Option<Child>, AdapterError> {
    let Some(image) = image() else {
        return Ok(None);
    };
    let read = |name: &str| std::env::var(name).ok();
    protect_lease_descriptor(&read);
    build_command(&image, display, &read)
        .process_group(0)
        .spawn()
        .map(Some)
        .map_err(failure)
}

fn run(display: &str) -> Result<(), AdapterError> {
    let endpoint = Endpoint::for_current(display)?;
    endpoint.prepare().map_err(failure)?;
    let lock = endpoint.take_lock(LOCK_WAIT_MS)?;
    let event = if lock.is_some() {
        ServeEvent::LockWon
    } else {
        ServeEvent::LockLost
    };
    if !step(ServeState::Starting, event)
        .1
        .contains(&ServeEffect::Serve)
    {
        return Ok(());
    }
    let stage = Stage::open(display)?;
    match std::fs::remove_file(&endpoint.socket) {
        Err(fault) if fault.kind() != std::io::ErrorKind::NotFound => return Err(failure(fault)),
        _ => {}
    }
    let listener = UnixListener::bind(&endpoint.socket).map_err(failure)?;
    endpoint.seal_socket().map_err(failure)?;
    listener.set_nonblocking(true).map_err(failure)?;
    let served = Server::new(stage, listener, endpoint).run();
    drop(lock);
    served
}

#[cfg(test)]
#[path = "process_tests.rs"]
mod tests;
