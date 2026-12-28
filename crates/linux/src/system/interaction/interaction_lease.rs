use std::ffi::{CStr, OsStr};
use std::os::fd::{OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::system::display::session_capabilities::running_in_sandbox_guest;
use agent_desktop_core::{
    AdapterError, Deadline, ErrorCode, INTERACTION_LEASE_FD_ENV, InteractionLease,
    InteractionLeaseScope, acquire_unix_interaction_lease_for,
    adopt_inherited_unix_interaction_lease,
};

use super::home_walk::{AnchoredRoot, anchored_lock_root};

const INVALID_FD: &str = "Inherited interaction lease FD must be a nonnegative integer";
const LOGIND_SEATS: &str = "/run/systemd/seats";
const RUN_USER: &str = "/run/user";
const RUNTIME_SHARED_MASK: u32 = 0o077;
const PASSWD_BUFFER_INITIAL: usize = 1024;
const PASSWD_BUFFER_MAX: usize = 64 * 1024;

/// The lock root this process resolved. Only `UserRuntime` and `UserHome` name
/// a directory the lease may use; the other states fail closed.
#[derive(Debug)]
enum LockRoot {
    UserRuntime(PathBuf),
    UserHome(AnchoredRoot),
    MissingSession(PathBuf),
    InvalidRuntime(String),
}

/// A resolved lock root plus the verified directory descriptor that keeps the
/// path handoff to the lease anchored for as long as the binding lives.
pub(crate) struct LockRootBinding {
    path: PathBuf,
    _pin: Option<OwnedFd>,
}

impl LockRootBinding {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

pub(crate) fn acquire(deadline: Deadline) -> Result<InteractionLease, AdapterError> {
    acquire_for(&InteractionLeaseScope::global(), deadline)
}

pub(crate) fn acquire_for(
    scope: &InteractionLeaseScope,
    deadline: Deadline,
) -> Result<InteractionLease, AdapterError> {
    let root = lock_root_binding()?;
    let Some(raw) = std::env::var_os(INTERACTION_LEASE_FD_ENV) else {
        return acquire_unix_interaction_lease_for(scope, deadline, root.path());
    };
    let raw = raw.into_string().map_err(|_| {
        AdapterError::new(
            ErrorCode::InvalidArgs,
            "Inherited interaction lease FD must be valid UTF-8",
        )
    })?;
    let fd = parse_fd(&raw)?;
    adopt_inherited_unix_interaction_lease(fd, deadline, root.path())
}

/// Resolves the lock root for this process: the guest's own runtime directory
/// inside a sandbox, otherwise `/run/user/<uid>`, and on a host with no logind
/// the account's passwd home. Every state either names one directory or
/// refuses, so processes of one user never lock different files.
pub(crate) fn lock_root_binding() -> Result<LockRootBinding, AdapterError> {
    let uid = unsafe { libc::geteuid() };
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    let selected = select_lock_root(
        running_in_sandbox_guest(),
        runtime.as_deref(),
        Path::new(LOGIND_SEATS),
        Path::new(RUN_USER),
        uid,
        passwd_home,
    );
    match selected {
        LockRoot::UserRuntime(path) => Ok(LockRootBinding { path, _pin: None }),
        LockRoot::UserHome(root) => Ok(LockRootBinding {
            path: root.path,
            _pin: Some(root.lock_dir),
        }),
        LockRoot::MissingSession(path) => Err(AdapterError::new(
            ErrorCode::Internal,
            format!("User runtime directory {} does not exist", path.display()),
        )
        .with_suggestion(
            "Log in to a desktop session and retry; logind creates the runtime directory at login.",
        )
        .unsent()),
        LockRoot::InvalidRuntime(detail) => {
            Err(AdapterError::new(ErrorCode::Internal, detail).unsent())
        }
    }
}

/// The resolved path without its pin, for test call sites that take the lease
/// through core themselves.
#[cfg(test)]
pub(crate) fn lock_root() -> Result<PathBuf, AdapterError> {
    Ok(lock_root_binding()?.path)
}

fn select_lock_root(
    guest: bool,
    runtime: Option<&Path>,
    seats: &Path,
    run_user: &Path,
    uid: u32,
    home_of: impl FnOnce(u32) -> Result<PathBuf, String>,
) -> LockRoot {
    if !guest {
        return resolve_lock_root(seats, run_user, uid, home_of);
    }
    match runtime {
        Some(path) => runtime_lock_root(path, uid),
        None => LockRoot::InvalidRuntime(
            "The sandbox guest has no XDG_RUNTIME_DIR for its interaction lease".to_owned(),
        ),
    }
}

fn resolve_lock_root(
    seats: &Path,
    run_user: &Path,
    uid: u32,
    home_of: impl FnOnce(u32) -> Result<PathBuf, String>,
) -> LockRoot {
    let session = run_user.join(uid.to_string());
    match std::fs::symlink_metadata(&session) {
        Ok(meta) if is_private_dir(&meta, uid) => LockRoot::UserRuntime(session),
        Ok(_) => LockRoot::InvalidRuntime(format!(
            "User runtime path {} is not a private user-owned directory",
            session.display()
        )),
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
            LockRoot::InvalidRuntime(format!("Could not inspect {}: {err}", session.display()))
        }
        Err(_) => logind_lock_root(seats, session, uid, home_of),
    }
}

fn logind_lock_root(
    seats: &Path,
    session: PathBuf,
    uid: u32,
    home_of: impl FnOnce(u32) -> Result<PathBuf, String>,
) -> LockRoot {
    match std::fs::symlink_metadata(seats) {
        Ok(meta) if meta.is_dir() => LockRoot::MissingSession(session),
        Ok(_) => LockRoot::InvalidRuntime(format!(
            "Logind marker {} is not a directory",
            seats.display()
        )),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => home_lock_root(home_of, uid),
        Err(err) => {
            LockRoot::InvalidRuntime(format!("Could not inspect {}: {err}", seats.display()))
        }
    }
}

/// Falls back to the account's passwd home on a host without logind, so every
/// process of one uid shares one lock whatever `HOME` and `AGENT_DESKTOP_HOME`
/// say.
fn home_lock_root(home_of: impl FnOnce(u32) -> Result<PathBuf, String>, uid: u32) -> LockRoot {
    match home_of(uid).and_then(|home| anchored_lock_root(&home, uid)) {
        Ok(root) => LockRoot::UserHome(root),
        Err(detail) => LockRoot::InvalidRuntime(detail),
    }
}

fn runtime_lock_root(path: &Path, uid: u32) -> LockRoot {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if is_private_dir(&meta, uid) => LockRoot::UserRuntime(path.to_path_buf()),
        Ok(_) => LockRoot::InvalidRuntime(format!(
            "Sandbox runtime path {} is not a private user-owned directory",
            path.display()
        )),
        Err(err) => {
            LockRoot::InvalidRuntime(format!("Could not inspect {}: {err}", path.display()))
        }
    }
}

fn is_private_dir(meta: &std::fs::Metadata, uid: u32) -> bool {
    !meta.file_type().is_symlink()
        && meta.is_dir()
        && meta.uid() == uid
        && meta.permissions().mode() & RUNTIME_SHARED_MASK == 0
}

/// Reads the account's home directory from the passwd database by uid, so
/// `HOME` and `AGENT_DESKTOP_HOME` cannot split one uid across two locks.
fn passwd_home(uid: u32) -> Result<PathBuf, String> {
    passwd_home_with(uid, PASSWD_BUFFER_INITIAL)
}

fn passwd_home_with(uid: u32, initial: usize) -> Result<PathBuf, String> {
    let mut buf = vec![0u8; initial.max(1)];
    loop {
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut found: *mut libc::passwd = std::ptr::null_mut();
        let status = unsafe {
            libc::getpwuid_r(
                uid,
                &mut entry,
                buf.as_mut_ptr().cast(),
                buf.len(),
                &mut found,
            )
        };
        if status == libc::ERANGE && buf.len() < PASSWD_BUFFER_MAX {
            buf.resize(buf.len() * 2, 0);
            continue;
        }
        if status != 0 {
            return Err(format!(
                "Could not read the passwd entry for uid {uid}: {}; the interaction lease has no lock root",
                std::io::Error::from_raw_os_error(status)
            ));
        }
        if found.is_null() || entry.pw_dir.is_null() {
            return Err(format!(
                "No passwd entry with a home directory exists for uid {uid}; create the account before running agent-desktop"
            ));
        }
        let raw = unsafe { CStr::from_ptr(entry.pw_dir) }.to_bytes();
        let home = Path::new(OsStr::from_bytes(raw));
        if !home.is_absolute() {
            return Err(format!(
                "Passwd home {} for uid {uid} is not an absolute path; fix the account's home directory",
                home.display()
            ));
        }
        return Ok(home.to_path_buf());
    }
}

fn parse_fd(raw: &str) -> Result<RawFd, AdapterError> {
    match raw.parse::<RawFd>() {
        Ok(fd) if fd >= 0 => Ok(fd),
        _ => Err(AdapterError::new(ErrorCode::InvalidArgs, INVALID_FD)),
    }
}

#[cfg(test)]
#[path = "interaction_lease_tests.rs"]
mod tests;
