//! Opening `interaction.lock`, waiting out contention, and proving the
//! handle that holds it names the canonical lock file.
//!
//! The leaf directory is pinned while the lock is opened, which already keeps
//! its name from being swapped; these three checks prove the handle itself:
//! its final path is the canonical lock path, its attributes carry no reparse
//! point, and its file identity is the identity the canonical path reports. A
//! handle that fails any of them is closed before anything is reported as
//! held, so a swap can never hand two processes an exclusive lease on two
//! different files.

use std::fs::File;
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, IntoRawHandle, RawHandle};
use std::path::Path;

use agent_desktop_core::{AdapterError, Deadline};
use windows_sys::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_ACCESS_DENIED,
    ERROR_SHARING_VIOLATION, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_ALWAYS,
    OPEN_EXISTING, ReadFile,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use super::dacl;
use super::identity::{self, FileIdentity};
use super::sid;
use super::{at, integrity_denied, lock_timeout, policy_denied, untrusted_at, win32_internal};
use crate::system::private_directory;
use crate::system::private_file::owner;

/// Share modes: one holder alone, or every holder that opens it shared.
pub(super) const EXCLUSIVE: u32 = 0;
pub(super) const SHARED: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE;

/// An exclusive lock handle that closes itself when the lease drops.
pub(super) struct OwnedLockHandle(HANDLE);

unsafe impl Send for OwnedLockHandle {}
unsafe impl Sync for OwnedLockHandle {}

impl From<File> for OwnedLockHandle {
    fn from(file: File) -> Self {
        Self(file.into_raw_handle() as HANDLE)
    }
}

impl Drop for OwnedLockHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

/// Takes the lock at `path` in a share mode, retrying while a holder it cannot
/// share with has it and refusing anything the post-open verification cannot
/// vouch for.
pub(super) fn acquire(
    path: &Path,
    share: u32,
    deadline: Deadline,
) -> Result<(OwnedLockHandle, u64), AdapterError> {
    let acl = dacl::lock_file_acl().map_err(at(path, "build_lock_acl"))?;
    let mut contention = 0_u64;
    loop {
        if deadline.is_expired() {
            return Err(lock_timeout(deadline, path, contention));
        }
        match private_directory::create_protected_file(
            path,
            GENERIC_READ | GENERIC_WRITE,
            share,
            OPEN_ALWAYS,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
            &acl,
        ) {
            Ok(lock) => {
                if deadline.is_expired() {
                    return Err(lock_timeout(deadline, path, contention));
                }
                verify(&lock, path)?;
                return Ok((OwnedLockHandle::from(lock), contention));
            }
            Err(error) => match error.raw_os_error().map(|code| code as u32) {
                Some(ERROR_SHARING_VIOLATION) => {
                    contention = contention.saturating_add(1);
                    let remaining = deadline.remaining();
                    if remaining.is_zero() {
                        return Err(lock_timeout(deadline, path, contention));
                    }
                    std::thread::sleep(remaining.min(std::time::Duration::from_millis(10)));
                }
                Some(ERROR_ACCESS_DENIED) => {
                    let rid = sid::process_token_integrity_rid().ok();
                    return Err(integrity_denied(rid));
                }
                _ => {
                    return Err(win32_internal(&format!(
                        "could not open the interaction lock: {error}"
                    )));
                }
            },
        }
    }
}

/// Duplicates a handle another process handed over, so this process owns the
/// one it holds.
pub(super) fn adopt(source: HANDLE) -> Result<File, AdapterError> {
    let mut target: HANDLE = std::ptr::null_mut();
    let duplicated = unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            source,
            GetCurrentProcess(),
            &mut target,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    };
    if duplicated == 0 {
        return Err(win32_internal(
            "DuplicateHandle failed adopting the interaction lease",
        ));
    }
    Ok(unsafe { File::from_raw_handle(target as RawHandle) })
}

/// What an adopted handle must satisfy beyond naming the canonical file: it
/// resolves to the canonical path, carries no reparse point, and really holds
/// both read and write data access.
///
/// The two access checks are what a decoy cannot pass. A handle opened for
/// `FILE_READ_ATTRIBUTES` alone names the right file and survives every
/// identity comparison, and a handle that carries only write access passes the
/// write check while refusing reads. Each proof is a no-op on content: a
/// zero-byte read, and `SetEndOfFile` given the length the file already has.
pub(super) fn verify_adopted(lock: &File, path: &Path) -> Result<(), AdapterError> {
    private_directory::validate_final_path(lock, path).map_err(|error| {
        policy_denied(
            None,
            &format!(
                "Inherited interaction lease does not resolve to the canonical lock file: {error}"
            ),
        )
    })?;
    let metadata = lock.metadata().map_err(|error| {
        policy_denied(
            None,
            &format!("Inherited interaction lease attributes could not be read: {error}"),
        )
    })?;
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(policy_denied(
            None,
            "Inherited interaction lease handle names a reparse point",
        ));
    }
    if !owner::directory_owner_is_eligible(lock).map_err(at(path, "read_lock_owner"))? {
        return Err(untrusted_at(
            path,
            "the lock file owner is not this process's token user, token owner or an \
             owner-eligible token group",
        ));
    }
    dacl::with_dacl(lock, dacl::require_lock_dacl).map_err(at(path, "read_lock_dacl"))?;
    require_read_access(lock).map_err(|error| {
        policy_denied(
            Some("lease_not_readable"),
            &format!("Inherited interaction lease handle does not carry read access: {error}"),
        )
    })?;
    lock.set_len(metadata.len()).map_err(|error| {
        policy_denied(
            Some("lease_not_writable"),
            &format!("Inherited interaction lease handle does not carry write access: {error}"),
        )
    })
}

/// Proves the handle carries read-data access: `ReadFile` asks the kernel for
/// `FILE_READ_DATA` before it looks at the byte count, so a zero-byte read is
/// refused on a write-only handle.
fn require_read_access(lock: &File) -> std::io::Result<()> {
    let mut probe = [0_u8; 1];
    let mut read = 0_u32;
    let read_ok = unsafe {
        ReadFile(
            lock.as_raw_handle() as HANDLE,
            probe.as_mut_ptr().cast(),
            0,
            &mut read,
            std::ptr::null_mut(),
        )
    };
    if read_ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// The identity the canonical lock path resolves to right now.
///
/// The open asks for `FILE_READ_ATTRIBUTES` alone, which Windows exempts from
/// share-access enforcement, so it succeeds against the exclusive holder this
/// same process just took. Raw [`std::io::Error`]s, because adoption answers
/// them as a policy refusal and the post-open verification as an untrusted
/// directory.
pub(super) fn read_attribute_only_identity(path: &Path) -> std::io::Result<FileIdentity> {
    let wide = private_directory::wide_null(path)?;
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error());
    }
    let result = identity::file_identity(handle);
    unsafe { CloseHandle(handle) };
    result
}

fn verify(lock: &File, path: &Path) -> Result<(), AdapterError> {
    private_directory::validate_final_path(lock, path).map_err(at(path, "resolve_lock"))?;
    let attributes = lock
        .metadata()
        .map_err(at(path, "inspect_lock"))?
        .file_attributes();
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(untrusted_at(path, "the lock file is a reparse point"));
    }
    if !owner::directory_owner_is_eligible(lock).map_err(at(path, "read_lock_owner"))? {
        return Err(untrusted_at(
            path,
            "the lock file owner is not this process's token user, token owner or an \
             owner-eligible token group",
        ));
    }
    dacl::with_dacl(lock, dacl::require_lock_dacl).map_err(at(path, "read_lock_dacl"))?;
    let opened = identity::file_identity(lock.as_raw_handle() as HANDLE).map_err(|error| {
        untrusted_at(
            path,
            &format!("the opened lock handle's identity could not be read: {error}"),
        )
    })?;
    if opened != read_attribute_only_identity(path).map_err(at(path, "read_canonical_identity"))? {
        return Err(untrusted_at(
            path,
            "the opened lock handle does not identify the canonical lock file",
        ));
    }
    Ok(())
}
