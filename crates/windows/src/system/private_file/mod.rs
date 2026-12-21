//! Windows hardening for core's five private-file primitives.
//!
//! Five measured behaviors drive five modules: per-component reparse-point
//! rejection (`path`), inherited-DACL protection (`dacl`),
//! `ReplaceFileW`-based atomic promotion with a
//! write-scoped temp lease (`replace`), owner-eligible-SID foreign-principal
//! detection (`owner`), and control-call-disciplined storage locality
//! (`locality`). Each override mirrors the portable default's observable
//! semantics — parent handling, create/append/lock open modes, the hashed
//! nonce temp naming, and the bounded-read limits — and adds only the
//! hardening the measured evidence justifies.
//!
//! State roots may be redirected by configuration, so their existing ACLs
//! are not assumed to match the user's profile defaults. Every private
//! directory and file is created with its protected DACL already applied —
//! SYSTEM, Administrators, and owner-eligible token SIDs — so no private
//! object ever exists with an ACE inherited from the root above it. Files are
//! also checked before reads or replacement, because a file that already
//! existed was not created by this code.
//!
//! Locality gates only the write surfaces (atomic writes, appends, lock
//! opens); reads stay ungated so observation commands keep working wherever
//! a readable artifact lives. Ownership checks accept the owner-eligible SID
//! set derived from the process token — `TokenUser`, `TokenOwner`, and any
//! `TokenGroups` entry flagged `SE_GROUP_OWNER` — because a single human's
//! `TokenOwner` flips between their own SID and `BUILTIN\Administrators` as
//! elevation changes, and comparing against `TokenOwner` alone would refuse a
//! path that same human created at a different elevation. They detect
//! pre-creation by a genuinely foreign principal and are not, and cannot be,
//! an isolation boundary between administrators.

pub(crate) mod dacl;
mod locality;
pub(crate) mod owner;
mod path;
mod replace;

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::Path;

use agent_desktop_core::{PrivateFileOps, bounded_read};
use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_APPEND_DATA, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_ALWAYS, OPEN_EXISTING,
};

use crate::system::private_directory;

/// The share mode Rust's own file opens use on Windows. Narrowing it
/// re-introduces the measured sharing-failure cluster the replacement path
/// documents, so every open here keeps that mask.
pub(super) const SHARED_OPEN: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;

/// Windows implementation of core's private-file seam, installed once per
/// process by the binary and FFI entry points.
#[derive(Debug, Default)]
pub struct WindowsPrivateFile;

impl WindowsPrivateFile {
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

impl PrivateFileOps for WindowsPrivateFile {
    fn write_atomic(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        let parent = private_parent(path)?;
        let destination_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| invalid_input("private file path has an invalid filename"))?;
        let _chain = path::ensure_private_directory_chain(parent)?;
        let destination = inspect_destination(path)?;
        let lease = replace::acquire_write_lease(parent)?;
        let (temporary, file) = replace::create_private_temp_file(&lease, destination_name)?;
        write_all_and_sync(file, bytes)?;
        replace::promote_temp_to_destination(path, &temporary, destination.merges_dacl())?;
        validate_written_destination(path)
    }

    fn write_cache_atomic(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        self.write_atomic(path, bytes)
    }

    fn open_private_append(&self, path: &Path) -> std::io::Result<File> {
        let _chain = path::require_private_directory_chain(private_parent(path)?)?;
        let file = open_created_private_file(
            path,
            FILE_APPEND_DATA | FILE_GENERIC_READ,
            OPEN_ALWAYS,
            "private append target",
        )?;
        require_private(&file, path, "private append target")?;
        locality::require_local_for_private_write(&file, "private append target")?;
        Ok(file)
    }

    fn open_private_lock(&self, path: &Path, create: bool) -> std::io::Result<File> {
        let parent = private_parent(path)?;
        let _chain = path::ensure_private_directory_chain(parent)?;
        let disposition = if create { OPEN_ALWAYS } else { OPEN_EXISTING };
        let file = open_created_private_file(
            path,
            GENERIC_READ | GENERIC_WRITE,
            disposition,
            "private lock file",
        )?;
        require_private_or_promote(&file, path, "private lock file")?;
        locality::require_local_for_private_write(&file, "private lock file")?;
        Ok(file)
    }

    fn read_private_bounded(&self, path: &Path, max_bytes: u64) -> std::io::Result<Vec<u8>> {
        read_private_bounded_path(path, max_bytes)
    }

    fn ensure_private(&self, path: &Path) -> std::io::Result<()> {
        path::ensure_private_directory_chain(path)?;
        Ok(())
    }

    fn directory_owned_by_current_user(
        &self,
        path: &Path,
        _meta: &std::fs::Metadata,
    ) -> std::io::Result<bool> {
        path::directory_owned_by_eligible_principal(path)
    }
}

/// The same bounded, no-follow, owner-checked read the private-file seam
/// performs, reachable from call sites inside this crate that hold a path
/// rather than the installed seam.
///
/// A child process that reads state-root files without going through core's
/// installed `PrivateFileOps` would otherwise follow a planted symlink, trust
/// a foreign-owned file, and read an unbounded one into memory - the three
/// things every other read of this state root refuses.
pub(crate) fn read_private_bounded_path(path: &Path, max_bytes: u64) -> std::io::Result<Vec<u8>> {
    let mut options = OpenOptions::new();
    options.read(true);
    let file = path::open_leaf_regular_no_follow(path, &mut options, "private file")?;
    require_readable_private(&file, path, "private file")?;
    bounded_read(file, max_bytes)
}

/// The directory a private file lives in.
///
/// A bare file name's parent is the empty path, which names no directory at
/// all; it means the working directory, and is validated there like any other
/// private parent rather than opened as an empty name.
fn private_parent(path: &Path) -> std::io::Result<&Path> {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => Ok(parent),
        Some(_) => Ok(Path::new(".")),
        None => Err(invalid_input("private file path has no parent")),
    }
}

/// Opens a private file leaf with the private DACL applied when this call
/// creates it. Windows ignores the descriptor for a leaf that already exists,
/// so the caller still verifies that one before relying on it.
fn open_created_private_file(
    path: &Path,
    access: u32,
    disposition: u32,
    what: &str,
) -> std::io::Result<File> {
    let acl = dacl::file_protected_acl()?;
    let file = private_directory::create_protected_file(
        path,
        access,
        SHARED_OPEN,
        disposition,
        FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
        &acl,
    )?;
    path::require_regular_leaf(&file, what)?;
    Ok(file)
}

/// What the name `write_atomic` is about to supersede.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Destination {
    Absent,
    Protected,
    InheritedPrivate,
}

impl Destination {
    /// Whether the substitution may merge the replaced file's DACL.
    ///
    /// `ReplaceFileW` preserves the replaced file's DACLs, which is right only
    /// when that DACL is already the protected private one. Anything else is
    /// substituted by a rename, so the name carries the DACL the temporary was
    /// created with instead of the inherited one.
    fn merges_dacl(self) -> bool {
        matches!(self, Self::Protected)
    }
}

/// Reads what `path` currently holds without touching it.
///
/// A destination that already carries accepted principals may be superseded:
/// the bytes are written into a newly created protected temporary either way,
/// so nothing is ever written through the existing object and its DACL is
/// never re-authored here. A retained handle on the parent can read that
/// object already, and rewriting its DACL would not take the access away.
fn inspect_destination(path: &Path) -> std::io::Result<Destination> {
    match path::open_leaf_for_validation(path, "private file destination") {
        Ok(file) => owner::require_owned_by_eligible_principal(&file, "private file destination")
            .and_then(|()| dacl::inspect_private(&file))
            .map(|state| match state {
                dacl::DaclState::ProtectedPrivate => Destination::Protected,
                dacl::DaclState::InheritedPrivate => Destination::InheritedPrivate,
            })
            .map_err(|error| privacy_error(path, error)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Destination::Absent),
        Err(error) => Err(error),
    }
}

fn validate_written_destination(path: &Path) -> std::io::Result<()> {
    let file = path::open_leaf_for_validation(path, "replaced private file")?;
    require_private(&file, path, "replaced private file")
}

/// Requires the leaf to be owned by an eligible principal and to end up
/// carrying the protected private DACL before it is written through.
///
/// Only a zero-byte lock file is promoted, because a lock holds no data. A file
/// that keeps receiving data is never promoted: a retained handle can read what
/// is appended later, so an inherited-private one is refused.
fn require_private_or_promote(file: &File, path: &Path, what: &str) -> std::io::Result<()> {
    owner::require_owned_by_eligible_principal(file, what)
        .and_then(|()| dacl::ensure_protected_private(file, path, false))
        .map_err(|error| privacy_error(path, error))
}

/// Requires the leaf to already carry the protected private DACL: the object a
/// replace just produced must not have needed promotion.
fn require_private(file: &File, path: &Path, what: &str) -> std::io::Result<()> {
    owner::require_owned_by_eligible_principal(file, what)
        .and_then(|()| dacl::require_protected_private(file))
        .map_err(|error| privacy_error(path, error))
}

/// The read-only shape: the same owner check and accepted principals, without
/// the protected bit. Reading an ordinary file that already exists keeps no
/// open write handle and admits no future data, so an inherited-but-accepted
/// DACL may be read through while it may never be written through.
fn require_readable_private(file: &File, path: &Path, what: &str) -> std::io::Result<()> {
    owner::require_owned_by_eligible_principal(file, what)
        .and_then(|()| dacl::require_private_principals(file))
        .map_err(|error| privacy_error(path, error))
}

fn privacy_error(path: &Path, error: std::io::Error) -> std::io::Error {
    agent_desktop_core::private_file_error(
        path,
        error,
        "Keep only this user, SYSTEM and Administrators on the folder's permissions, or set AGENT_DESKTOP_HOME to a folder under your user profile.",
    )
}

fn write_all_and_sync(mut file: File, bytes: &[u8]) -> std::io::Result<()> {
    file.write_all(bytes)?;
    file.sync_all()
}

fn invalid_input(message: &'static str) -> std::io::Error {
    std::io::Error::new(ErrorKind::InvalidData, message)
}

fn permission_denied(message: impl Into<String>) -> std::io::Error {
    std::io::Error::new(ErrorKind::PermissionDenied, message.into())
}

#[cfg(test)]
pub(crate) mod tests;
