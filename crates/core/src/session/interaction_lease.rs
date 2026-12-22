#[cfg(unix)]
use std::path::PathBuf;
use std::sync::Arc;

#[cfg(unix)]
use crate::session::lease_scope::InteractionLeaseScope;
use crate::{AdapterError, Deadline};
#[cfg(unix)]
use crate::{ErrorCode, storage::file_lock::FileLock};

pub struct InteractionLease {
    _guard: Option<Arc<dyn Send + Sync>>,
    #[cfg(unix)]
    files: Option<UnixHeld>,
    #[cfg(unix)]
    _process_guard: Option<Arc<crate::session::process_lease_guard::ProcessLeaseGuard>>,
    deadline: Deadline,
    contention_count: u64,
}

/// The lock files a lease holds: the machine-wide one, and for an application
/// lease, which holds that one shared, the application's own.
#[cfg(unix)]
#[derive(Clone)]
struct UnixHeld {
    app_locks: Vec<Arc<FileLock>>,
    primary: Arc<FileLock>,
    inheritable: bool,
}

#[cfg(unix)]
pub const INTERACTION_LEASE_FD_ENV: &str = "AGENT_DESKTOP_INTERACTION_LEASE_FD";

impl InteractionLease {
    pub fn guarded(
        deadline: Deadline,
        guard: impl Send + Sync + 'static,
    ) -> Result<Self, AdapterError> {
        Ok(Self {
            _guard: Some(Arc::new(guard)),
            #[cfg(unix)]
            files: None,
            #[cfg(unix)]
            _process_guard: None,
            deadline,
            contention_count: 0,
        })
    }

    pub fn deadline(&self) -> Deadline {
        self.deadline
    }

    /// Shares the held interaction ownership with a fresh recovery deadline.
    pub fn with_deadline(&self, deadline: Deadline) -> Self {
        Self {
            _guard: self._guard.clone(),
            #[cfg(unix)]
            files: self.files.clone(),
            #[cfg(unix)]
            _process_guard: self._process_guard.clone(),
            deadline,
            contention_count: self.contention_count,
        }
    }

    pub fn contention_count(&self) -> u64 {
        self.contention_count
    }

    #[cfg(unix)]
    pub fn duplicate_inheritable_fd(&self) -> Result<std::os::fd::OwnedFd, AdapterError> {
        self.files
            .as_ref()
            .filter(|files| files.inheritable)
            .ok_or_else(|| AdapterError::not_supported("interaction lease descriptor inheritance"))?
            .primary
            .duplicate_inheritable()
    }

    /// Copies of every lock this lease holds, including an application lease.
    /// The copies keep those locks after this lease is dropped. They are not
    /// the descriptor a child adopts as the machine-wide lease.
    #[cfg(unix)]
    pub fn duplicate_lock_fds(&self) -> Result<Vec<std::os::fd::OwnedFd>, AdapterError> {
        let files = self.files.as_ref().ok_or_else(|| {
            AdapterError::not_supported("interaction lease descriptor inheritance")
        })?;
        std::iter::once(&files.primary)
            .chain(&files.app_locks)
            .map(|lock| lock.duplicate_inheritable())
            .collect()
    }

    /// The machine-wide lease when `app_locks` is empty, and otherwise an
    /// application lease, whose `primary` is held shared and so is never handed
    /// to a child as the machine-wide one.
    #[cfg(unix)]
    fn from_file_locks(
        deadline: Deadline,
        primary: FileLock,
        app_locks: Vec<FileLock>,
        process_guard: crate::session::process_lease_guard::ProcessLeaseGuard,
    ) -> Self {
        let contention_count = std::iter::once(&primary)
            .chain(&app_locks)
            .map(FileLock::contention_count)
            .fold(process_guard.contention_count(), u64::saturating_add);
        Self {
            _guard: None,
            files: Some(UnixHeld {
                inheritable: app_locks.is_empty(),
                app_locks: app_locks.into_iter().map(Arc::new).collect(),
                primary: Arc::new(primary),
            }),
            _process_guard: Some(Arc::new(process_guard)),
            deadline,
            contention_count,
        }
    }

    /// A guarded lease that reports the contention it earned rather than a
    /// hardcoded zero, so a platform lease that queued behind another holder
    /// before it acquired reports that queueing in the success-path envelope
    /// (`ref_action_poll_state.rs`'s `lease_contention_count`) instead of
    /// understating it.
    pub fn guarded_with_contention(
        deadline: Deadline,
        guard: impl Send + Sync + 'static,
        contention_count: u64,
    ) -> Self {
        Self {
            _guard: Some(Arc::new(guard)),
            #[cfg(unix)]
            files: None,
            #[cfg(unix)]
            _process_guard: None,
            deadline,
            contention_count,
        }
    }
}

pub const INTERACTION_LEASE_PURPOSE: &str = "desktop interaction lease";
#[cfg(unix)]
const APPLICATION_LEASE_PURPOSE: &str = "desktop application lease";
#[cfg(unix)]
const GATE_FILE_NAME: &str = "interaction.gate";

/// Marks a lease acquire timeout as `not_delivered`: the lease is taken before
/// any delivery, so a lease that was never acquired delivered nothing. The
/// `lease: not_acquired` detail tells recovery that the command never ran.
pub fn lease_not_acquired(error: AdapterError) -> AdapterError {
    if error.code == crate::ErrorCode::Timeout {
        error
            .with_disposition(crate::DeliverySemantics::not_delivered())
            .with_details(serde_json::json!({ "lease": "not_acquired" }))
    } else {
        error
    }
}

/// The error for an interaction lease held by another command for the whole wait.
pub fn interaction_lease_timeout(deadline: Deadline, details: serde_json::Value) -> AdapterError {
    lease_not_acquired(crate::storage::file_lock::lock_wait_timeout(
        deadline,
        INTERACTION_LEASE_PURPOSE,
        details,
    ))
}

/// Acquires the desktop interaction lease kept under `root`. The adapter
/// chooses a per-user directory that no other account can create first.
#[cfg(unix)]
pub fn acquire_unix_interaction_lease(
    deadline: Deadline,
    root: &std::path::Path,
) -> Result<InteractionLease, AdapterError> {
    acquire_unix_interaction_lease_for(&InteractionLeaseScope::global(), deadline, root)
}

/// As [`acquire_unix_interaction_lease`], for `scope`. An application lease
/// holds the machine-wide lock shared, so a machine-wide lease waits for it and
/// it waits for a machine-wide lease, and then the application's own locks,
/// kept beside it. The machine-wide lock is always taken first.
///
/// The system gives a shared lock to whoever asks, also past a machine-wide
/// lease that waits for it. Application leases of other processes that keep
/// overlapping would then hold that one off until its deadline. So every lease
/// waits for the machine-wide lock behind a gate, which one at a time holds.
#[cfg(unix)]
pub fn acquire_unix_interaction_lease_for(
    scope: &InteractionLeaseScope,
    deadline: Deadline,
    root: &std::path::Path,
) -> Result<InteractionLease, AdapterError> {
    let stems = scope.app_lock_stems();
    let process_guard =
        crate::session::process_lease_guard::ProcessLeaseGuard::acquire_apps(&stems, deadline)?;
    let path = interaction_lock_path_at(root)?;
    let gate = FileLock::acquire(
        &path.with_file_name(GATE_FILE_NAME),
        deadline,
        INTERACTION_LEASE_PURPOSE,
    )
    .map_err(lease_not_acquired)?;
    let primary = if stems.is_empty() {
        FileLock::acquire(&path, deadline, INTERACTION_LEASE_PURPOSE)
    } else {
        FileLock::acquire_shared(&path, deadline, INTERACTION_LEASE_PURPOSE)
    }
    .map_err(lease_not_acquired)?;
    let gate_contention = gate.contention_count();
    drop(gate);
    let apps = path.with_file_name("apps");
    if !stems.is_empty() {
        ensure_unix_runtime_directory(&apps, unsafe { libc::geteuid() })?;
    }
    let app_locks = stems
        .iter()
        .map(|stem| {
            let path = apps.join(format!("{stem}.lock"));
            FileLock::acquire(&path, deadline, APPLICATION_LEASE_PURPOSE)
                .map_err(lease_not_acquired)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut lease = InteractionLease::from_file_locks(deadline, primary, app_locks, process_guard);
    lease.contention_count = lease.contention_count.saturating_add(gate_contention);
    Ok(lease)
}

#[cfg(unix)]
fn interaction_lock_path_at(root: &std::path::Path) -> Result<PathBuf, AdapterError> {
    let uid = unsafe { libc::geteuid() };
    let directory = root.join(format!("agent-desktop-{uid}"));
    ensure_unix_runtime_directory(&directory, uid)?;
    Ok(directory.join("interaction.lock"))
}

/// Adopts an interaction lease descriptor inherited from a parent that holds
/// the lock under the same `root`.
#[cfg(unix)]
pub fn adopt_inherited_unix_interaction_lease(
    raw_fd: std::os::fd::RawFd,
    deadline: Deadline,
    root: &std::path::Path,
) -> Result<InteractionLease, AdapterError> {
    let process_guard = crate::session::process_lease_guard::ProcessLeaseGuard::acquire(deadline)?;
    let uid = unsafe { libc::geteuid() };
    let directory = root.join(format!("agent-desktop-{uid}"));
    validate_unix_runtime_directory(&directory, uid)?;
    let path = directory.join("interaction.lock");
    let lock = FileLock::adopt_inherited(
        raw_fd,
        &path,
        deadline,
        "inherited desktop interaction lease",
    )
    .map_err(lease_not_acquired)?;
    Ok(InteractionLease::from_file_locks(
        deadline,
        lock,
        Vec::new(),
        process_guard,
    ))
}

#[cfg(unix)]
fn ensure_unix_runtime_directory(
    directory: &std::path::Path,
    uid: u32,
) -> Result<(), AdapterError> {
    use std::os::unix::fs::DirBuilderExt;

    match std::fs::symlink_metadata(directory) {
        Ok(_) => validate_unix_runtime_directory(directory, uid),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match std::fs::DirBuilder::new().mode(0o700).create(directory) {
                Ok(()) => validate_unix_runtime_directory(directory, uid),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    validate_unix_runtime_directory(directory, uid)
                }
                Err(error) => Err(runtime_io_error(error)),
            }
        }
        Err(error) => Err(runtime_io_error(error)),
    }
}

#[cfg(unix)]
fn validate_unix_runtime_directory(
    directory: &std::path::Path,
    uid: u32,
) -> Result<(), AdapterError> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let metadata = std::fs::symlink_metadata(directory).map_err(runtime_io_error)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() || metadata.uid() != uid {
        return Err(AdapterError::new(
            ErrorCode::Internal,
            "Interaction runtime directory is not a private user-owned directory",
        ));
    }
    if metadata.permissions().mode() & 0o077 != 0 {
        std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))
            .map_err(runtime_io_error)?;
    }
    Ok(())
}

#[cfg(unix)]
fn runtime_io_error(error: std::io::Error) -> AdapterError {
    AdapterError::new(ErrorCode::Internal, error.to_string())
}

#[cfg(all(unix, test))]
pub(crate) fn exclusive_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
#[path = "interaction_lease_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "scoped_lease_tests.rs"]
mod scoped_tests;
