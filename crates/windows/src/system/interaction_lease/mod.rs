//! The Windows cross-process desktop-interaction lease.
//!
//! An exclusive `CreateFileW` open of a canonical, token-derived lock file
//! gives Windows the exclusivity property macOS gets from `flock`. An
//! inherited handle is adoptable only after two independent checks both
//! pass: a **file-identity** comparison against the canonical path, and an
//! **exclusivity probe**, because a handle's share mode cannot be read back
//! on Windows and identity alone proves naming rather than exclusion.
//!
//! Split into submodules because the lock implementation plus its identity
//! and DACL verification does not fit `system/adapter.rs`'s remaining
//! headroom under the 400-line cap, the same reasoning that already forced
//! `system/private_file` into a directory: `sid` (token/well-known SID
//! reads), `dacl` (the lease DACL shapes and their read-back), `directory`
//! (token-derived root resolution, protected creation, and the pinned per-user
//! lease folder), `lock` (the lock open, contention, and post-open
//! verification), and `identity` (file identity and the exclusivity probe).

mod dacl;
mod directory;
mod identity;
mod lock;
mod sid;

use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;

use agent_desktop_core::{
    AdapterError, Deadline, ErrorCode, INTERACTION_LEASE_PURPOSE, InteractionLease,
    InteractionLeaseScope, ProcessLeaseGuard, interaction_lease_timeout,
};

/// Read by the adapter override to choose adoption over self-acquire.
/// Deliberately distinct from a live e2e harness's own process-handoff
/// variable: this one is the product's own protocol, so no non-agent child
/// ever inherits it by accident, and the harness's own handoff stays
/// independently testable from the product's adoption path.
pub(crate) const INTERACTION_LEASE_HANDLE_ENV: &str = "AGENT_DESKTOP_INTERACTION_LEASE_HANDLE";

const LOCK_FILE_NAME: &str = "interaction.lock";
const GATE_FILE_NAME: &str = "interaction.gate";
const LEASE_PURPOSE: &str = INTERACTION_LEASE_PURPOSE;

/// The lease a parent handed over in [`INTERACTION_LEASE_HANDLE_ENV`], which is
/// the machine-wide one, or a lease of this process's own for `scope`.
pub(crate) fn acquire_or_adopt(
    scope: &InteractionLeaseScope,
    deadline: Deadline,
) -> Result<InteractionLease, AdapterError> {
    let Ok(value) = std::env::var(INTERACTION_LEASE_HANDLE_ENV) else {
        return acquire(scope, deadline);
    };
    let raw = value.parse::<isize>().map_err(|_| {
        AdapterError::new(
            ErrorCode::InvalidArgs,
            "Inherited interaction lease handle must be a valid integer",
        )
    })?;
    adopt_inherited(raw, deadline)
}

/// Takes the lease for `scope`. The machine-wide lease opens the lock file with
/// no sharing. An application lease opens it shared, so it waits for a
/// machine-wide lease and a machine-wide lease waits for it, and then opens the
/// application's own lock files beside it with no sharing.
///
/// A shared open succeeds past a machine-wide lease that waits, so application
/// leases of other processes that keep overlapping would hold that one off.
/// Every lease therefore waits for the lock file behind a gate, which one at a
/// time holds.
fn acquire(
    scope: &InteractionLeaseScope,
    deadline: Deadline,
) -> Result<InteractionLease, AdapterError> {
    acquire_impl(&directory::canonical_root()?, scope, deadline)
}

fn adopt_inherited(
    raw_handle: isize,
    deadline: Deadline,
) -> Result<InteractionLease, AdapterError> {
    adopt_inherited_impl(&directory::canonical_root()?, raw_handle, deadline)
}

/// The path a production acquisition resolves to. Pure path computation -
/// no directory creation, no validation - so a test proving the environment
/// cannot move it needs nothing more than a live process token. Test-only:
/// the environment-independence check and the adapter-resolves-the-real-path
/// check use it as an independent oracle for the path `acquire` and
/// `adopt_inherited` resolve.
#[cfg(test)]
pub(crate) fn canonical_lock_path() -> Result<PathBuf, AdapterError> {
    lock_path_under(&directory::canonical_root()?)
}

#[cfg(test)]
pub(crate) fn canonical_lock_path_at(root: &Path) -> Result<PathBuf, AdapterError> {
    lock_path_under(root)
}

/// Test-only seam mirroring core's `acquire_unix_interaction_lease_at`: the
/// only way this module's own contention/adoption/directory tests can run
/// without contending for the real machine-global lock. `acquire` and
/// `adopt_inherited` above are the only production callers of the resolver,
/// and neither takes a root parameter, so no environment or test hook can
/// redirect them.
#[cfg(test)]
pub(crate) fn acquire_at(
    root: &Path,
    deadline: Deadline,
) -> Result<InteractionLease, AdapterError> {
    acquire_impl(root, &InteractionLeaseScope::global(), deadline)
}

#[cfg(test)]
pub(crate) fn adopt_inherited_at(
    root: &Path,
    raw_handle: isize,
    deadline: Deadline,
) -> Result<InteractionLease, AdapterError> {
    adopt_inherited_impl(root, raw_handle, deadline)
}

#[cfg(test)]
fn lock_path_under(root: &Path) -> Result<PathBuf, AdapterError> {
    Ok(root.join(directory::leaf_name()?).join(LOCK_FILE_NAME))
}

fn acquire_impl(
    root: &Path,
    scope: &InteractionLeaseScope,
    deadline: Deadline,
) -> Result<InteractionLease, AdapterError> {
    let stems = scope.app_lock_stems();
    let process_guard = ProcessLeaseGuard::acquire_apps(&stems, deadline)?;
    let process_contention = process_guard.contention_count();
    let pinned = directory::ensure_private(root)?;
    let path = pinned.lock_path();
    let share = if stems.is_empty() {
        lock::EXCLUSIVE
    } else {
        lock::SHARED
    };
    let gate = path.with_file_name(GATE_FILE_NAME);
    let (gate, gate_contention) = lock::acquire(&gate, lock::EXCLUSIVE, deadline)?;
    let (handle, file_contention) = lock::acquire(&path, share, deadline)?;
    drop(gate);
    let mut contention = file_contention
        .saturating_add(gate_contention)
        .saturating_add(process_contention);
    let mut apps = Vec::with_capacity(stems.len());
    for stem in &stems {
        let path = path.with_file_name(format!("app-{stem}.lock"));
        let (handle, waited) = lock::acquire(&path, lock::EXCLUSIVE, deadline)?;
        contention = contention.saturating_add(waited);
        apps.push(handle);
    }
    let guard = WindowsLeaseGuard {
        handle,
        _apps: apps,
        _process: process_guard,
        _pinned: pinned,
    };
    Ok(InteractionLease::guarded_with_contention(
        deadline, guard, contention,
    ))
}

fn adopt_inherited_impl(
    root: &Path,
    raw_handle: isize,
    deadline: Deadline,
) -> Result<InteractionLease, AdapterError> {
    let process_guard = ProcessLeaseGuard::acquire(deadline)?;
    let pinned = directory::ensure_private(root)?;
    let path = pinned.lock_path();
    let inherited: windows_sys::Win32::Foundation::HANDLE =
        raw_handle as windows_sys::Win32::Foundation::HANDLE;
    if !identity::is_disk_file(inherited) {
        return Err(policy_denied(
            None,
            "Inherited interaction lease handle is not a disk file",
        ));
    }
    let inherited_identity = identity::file_identity(inherited).map_err(|error| {
        policy_denied(
            None,
            &format!("could not read inherited interaction lease identity: {error}"),
        )
    })?;
    let canonical_identity = lock::read_attribute_only_identity(&path).map_err(|error| {
        policy_denied(
            None,
            &format!("could not read the canonical lock path's identity: {error}"),
        )
    })?;
    if inherited_identity != canonical_identity {
        return Err(policy_denied(
            None,
            "Inherited interaction lease does not identify the canonical lock file",
        ));
    }
    if !identity::probes_as_exclusively_held(&path).map_err(win32_internal_from)? {
        return Err(policy_denied(
            Some("lease_not_exclusive"),
            "Inherited interaction lease is not held exclusively",
        ));
    }
    let duplicated = lock::adopt(inherited)?;
    lock::verify_adopted(&duplicated, &path)?;
    let contention = process_guard.contention_count();
    let guard = WindowsLeaseGuard {
        handle: lock::OwnedLockHandle::from(duplicated),
        _apps: Vec::new(),
        _process: process_guard,
        _pinned: pinned,
    };
    Ok(InteractionLease::guarded_with_contention(
        deadline, guard, contention,
    ))
}

/// Owns the lock handle, the application lock handles beside it, the in-process
/// double-acquire guard, and the pinned per-user lease folder. None of them is
/// read again once constructed -
/// they exist for what their `Drop` releases, which is the lock itself and the
/// pin that kept the lease folder's name unswappable for as long as the lease
/// lived.
struct WindowsLeaseGuard {
    #[allow(dead_code)]
    handle: lock::OwnedLockHandle,
    #[allow(dead_code)]
    _apps: Vec<lock::OwnedLockHandle>,
    #[allow(dead_code)]
    _process: ProcessLeaseGuard,
    #[allow(dead_code)]
    _pinned: directory::PinnedLeaseDir,
}

fn lock_timeout(deadline: Deadline, path: &Path, contention_count: u64) -> AdapterError {
    interaction_lease_timeout(
        deadline,
        serde_json::json!({
            "kind": "lock_timeout",
            "purpose": LEASE_PURPOSE,
            "path": path.display().to_string(),
            "contention_count": contention_count,
        }),
    )
}

fn policy_denied(kind: Option<&str>, message: &str) -> AdapterError {
    let error = AdapterError::new(ErrorCode::PolicyDenied, message);
    match kind {
        Some(kind) => error.with_details(serde_json::json!({ "kind": kind })),
        None => error,
    }
}

fn integrity_denied(rid: Option<u32>) -> AdapterError {
    let mut details = serde_json::json!({ "kind": "lease_integrity_denied" });
    if let Some(rid) = rid {
        details["integrity_rid"] = serde_json::json!(rid);
    }
    AdapterError::new(
        ErrorCode::PermDenied,
        "Interaction lease acquisition was denied by mandatory integrity policy",
    )
    .with_details(details)
}

/// A lock directory that cannot be trusted stops the command before the lease
/// is taken, so nothing was delivered and a retry cannot double-deliver.
pub(super) fn untrusted(message: &str) -> AdapterError {
    AdapterError::new(ErrorCode::Internal, message)
        .with_details(serde_json::json!({
            "kind": "lease_directory_untrusted",
        }))
        .with_disposition(agent_desktop_core::DeliverySemantics::not_delivered())
}

pub(super) fn untrusted_at(path: &Path, message: &str) -> AdapterError {
    untrusted(message).with_details(serde_json::json!({ "path": path.to_string_lossy() }))
}

pub(super) fn io_untrusted(error: std::io::Error) -> AdapterError {
    let denied = error.kind() == std::io::ErrorKind::PermissionDenied;
    let refusal = untrusted(&format!("lock directory is not trustworthy: {error}"));
    if denied {
        return refusal.with_suggestion(
            "The lock directory belongs to another account, was created at a different elevation, \
             or lets an account outside SYSTEM and Administrators remove it. Remove it as an \
             administrator so agent-desktop creates it again, or run from the account and \
             elevation that created it.",
        );
    }
    refusal
}

/// Names the step that failed, so a refusal reported from a machine this code
/// has never run on says which call was refused.
pub(super) fn step(step: &'static str) -> impl FnOnce(std::io::Error) -> AdapterError {
    move |error| io_untrusted(error).with_details(serde_json::json!({ "step": step }))
}

/// [`step`], plus the path the refused call was working on.
pub(super) fn at<'a>(
    path: &'a Path,
    step: &'static str,
) -> impl FnOnce(std::io::Error) -> AdapterError + 'a {
    move |error| {
        io_untrusted(error).with_details(serde_json::json!({
            "path": path.to_string_lossy(),
            "step": step,
        }))
    }
}

/// Refuses an untrusted user profile directory without ever recommending
/// deleting the profile folder itself.
pub(super) fn untrusted_profile(path: &Path, message: &str) -> AdapterError {
    untrusted_at(path, message).with_suggestion(
        "Check the owner and permissions on the user profile directory so only SYSTEM, \
         BUILTIN\\Administrators, and this account can modify it. Do not delete the Windows user \
         profile folder.",
    )
}

/// [`untrusted_profile`] for an I/O or security check failure on the user
/// profile directory, naming the step that failed.
pub(super) fn at_profile<'a>(
    path: &'a Path,
    step: &'static str,
) -> impl FnOnce(std::io::Error) -> AdapterError + 'a {
    move |error| {
        untrusted_profile(
            path,
            &format!("user profile directory is not trustworthy: {error}"),
        )
        .with_details(serde_json::json!({ "step": step }))
    }
}

pub(super) fn win32_internal(message: &str) -> AdapterError {
    AdapterError::internal(format!("{message}: {}", std::io::Error::last_os_error()))
}

pub(super) fn win32_internal_from(error: std::io::Error) -> AdapterError {
    AdapterError::internal(error.to_string())
}

#[cfg(test)]
#[path = "tests.rs"]
pub(crate) mod tests;

#[cfg(test)]
#[path = "adoption_tests.rs"]
mod adoption_tests;

#[cfg(test)]
#[path = "directory_tests.rs"]
mod directory_tests;

#[cfg(test)]
#[path = "directory_acl_tests.rs"]
mod directory_acl_tests;
