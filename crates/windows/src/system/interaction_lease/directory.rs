//! The lock directory: resolving the canonical root from the process token,
//! creating the per-user lease folder there, and pinning it for the life of the
//! lease.
//!
//! The root is the current user's profile directory, resolved with
//! `GetUserProfileDirectoryW` from the process token rather than from
//! `%USERPROFILE%`: it reads the profile mapping that `HKLM` holds for the
//! token's SID, so an isolated environment block cannot move it, and a standard
//! user, a UAC-elevated process of that user, and a child created with
//! `CreateRestrictedToken` all resolve the same directory.
//!
//! Inside it this code creates exactly one folder, `.agent-desktop-lease-<SID>`,
//! with a protected three-principal DACL. That folder is the whole shared state:
//! no other account can open it, so no other account can replace its name, fill
//! it, or hold a handle that could refuse this process's open. The profile
//! directory above it is only read - never created, never re-authored - and must
//! hand no other account a right that could delete, create inside, re-point or
//! re-author the lease folder.
//!
//! The folder is pinned through [`private_directory::pin_directory_no_follow`]
//! with a share mode that omits `FILE_SHARE_DELETE`, so its name cannot be
//! renamed or re-pointed while the lease lives. Returning that handle in
//! [`PinnedLeaseDir`] keeps the validation and the `interaction.lock` acquired
//! afterwards addressing the same directory.

#[cfg(test)]
use std::cell::RefCell;
use std::fs::File;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INSUFFICIENT_BUFFER, HANDLE};
use windows_sys::Win32::Security::TOKEN_QUERY;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_LIST_DIRECTORY,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, READ_CONTROL,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

#[link(name = "userenv")]
unsafe extern "system" {
    fn GetUserProfileDirectoryW(token: HANDLE, profile_dir: *mut u16, size: *mut u32) -> i32;
}

use super::dacl;
use super::sid;
use super::{
    at, at_profile, io_untrusted, step, untrusted_at, untrusted_profile, win32_internal_from,
};
use crate::system::private_directory;
use crate::system::private_file::owner;
use agent_desktop_core::AdapterError;

const EXTENDED_LENGTH_PREFIX: &str = r"\\?\";
const LEASE_DIR_PREFIX: &str = ".agent-desktop-lease-";

/// What the profile directory is opened with: attributes, owner and DACL only.
/// Requesting no data access is what exempts this open from share enforcement,
/// so an account holding the profile with `share = 0` cannot refuse it.
const PARENT_ACCESS: u32 = FILE_READ_ATTRIBUTES | READ_CONTROL;
const PARENT_SHARE: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;

/// What the lease folder is pinned with: a data-access right so the handle takes
/// part in share enforcement, and no `FILE_SHARE_DELETE`, so the name cannot be
/// renamed or re-pointed while the lease lives.
const LEAF_ACCESS: u32 = FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | READ_CONTROL;
const LEAF_SHARE: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE;

#[cfg(test)]
thread_local! {
    static CREATE_RACE: RefCell<Option<(PathBuf, PathBuf)>> = const { RefCell::new(None) };
}

/// The per-user lease folder, held open without `FILE_SHARE_DELETE` for as long
/// as the lease that created it lives.
#[derive(Debug)]
pub(super) struct PinnedLeaseDir {
    _leaf_pin: File,
    path: PathBuf,
}

impl PinnedLeaseDir {
    pub(super) fn lock_path(&self) -> PathBuf {
        self.path.join(super::LOCK_FILE_NAME)
    }
}

/// Validates the profile directory, creates or validates the lease folder
/// inside it, and returns the pinned folder.
pub(super) fn ensure_private(root: &Path) -> Result<PinnedLeaseDir, AdapterError> {
    validate_parent(root)?;
    let path = root.join(leaf_name()?);
    let leaf_pin = create_and_pin_leaf(&path)?;
    validate_leaf(&leaf_pin, &path)?;
    Ok(PinnedLeaseDir {
        _leaf_pin: leaf_pin,
        path,
    })
}

/// The lease folder's name: the token user in `S-1-5-...` form, so it names
/// exactly the account whose profile holds it.
pub(super) fn leaf_name() -> Result<String, AdapterError> {
    let token_user = sid::process_token_user_sid().map_err(win32_internal_from)?;
    let sid = token_user.to_string_form().map_err(win32_internal_from)?;
    Ok(format!("{LEASE_DIR_PREFIX}{sid}"))
}

/// The current user's profile directory. Its parent (`C:\Users`) is
/// canonicalized once so an OS-level redirect above the profile resolves once,
/// while the profile component itself is joined literally so a reparse point
/// planted on the profile folder is caught by `validate_parent` rather than
/// silently followed.
pub(super) fn canonical_root() -> Result<PathBuf, AdapterError> {
    let profile = user_profile_directory()?;
    let (Some(parent), Some(name)) = (profile.parent(), profile.file_name()) else {
        return Err(untrusted_profile(
            &profile,
            "the user profile directory has no parent component",
        ));
    };
    let canonical_parent =
        std::fs::canonicalize(parent).map_err(at_profile(parent, "resolve_profile_parent"))?;
    Ok(strip_extended_prefix(&canonical_parent).join(name))
}

/// [`GetUserProfileDirectoryW`] over the process token: the profile the token's
/// SID owns, whatever the environment block says.
fn user_profile_directory() -> Result<PathBuf, AdapterError> {
    let token = ProcessToken::open().map_err(step("open_token"))?;
    let mut buffer = vec![0_u16; 300];
    for _ in 0..4 {
        let mut needed = buffer.len() as u32;
        let wrote = unsafe { GetUserProfileDirectoryW(token.0, buffer.as_mut_ptr(), &mut needed) };
        if wrote != 0 {
            let length = buffer
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(buffer.len());
            return Ok(PathBuf::from(String::from_utf16_lossy(&buffer[..length])));
        }
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32)
            || needed as usize <= buffer.len()
        {
            return Err(step("resolve_profile")(error));
        }
        buffer = vec![0_u16; needed as usize + 1];
    }
    Err(step("resolve_profile")(std::io::Error::from_raw_os_error(
        ERROR_INSUFFICIENT_BUFFER as i32,
    )))
}

/// Every answer the profile directory must give before this code creates the
/// lease folder inside it, or looks for one already there.
fn validate_parent(root: &Path) -> Result<(), AdapterError> {
    let parent = private_directory::pin_directory_no_follow(root, PARENT_ACCESS, PARENT_SHARE)
        .map_err(at_profile(root, "open_parent"))?;
    require_directory(&parent).map_err(at_profile(root, "inspect_parent"))?;
    private_directory::validate_final_path(&parent, root)
        .map_err(at_profile(root, "resolve_parent"))?;
    require_parent_owner(&parent, root)?;
    dacl::with_dacl(&parent, dacl::require_no_foreign_mutation)
        .map_err(at_profile(root, "read_parent_dacl"))?;
    Ok(())
}

fn create_and_pin_leaf(leaf: &Path) -> Result<File, AdapterError> {
    let acl = dacl::leaf_directory_acl().map_err(io_untrusted)?;
    #[cfg(test)]
    inject_create_race(leaf);
    private_directory::create_protected(leaf, &acl).map_err(at(leaf, "create_leaf"))?;
    let pin = pin_directory(leaf).map_err(at(leaf, "open_leaf"))?;
    require_directory(&pin).map_err(at(leaf, "inspect_leaf"))?;
    Ok(pin)
}

/// The lease folder's own answers: it resolves to its literal path, this token
/// owns it, and its DACL names only the three principals and is protected, so
/// nothing inherited can still reach it.
fn validate_leaf(pin: &File, leaf: &Path) -> Result<(), AdapterError> {
    private_directory::validate_final_path(pin, leaf).map_err(at(leaf, "resolve_leaf"))?;
    if !owner::directory_owner_is_eligible(pin).map_err(at(leaf, "read_leaf_owner"))? {
        return Err(untrusted_at(
            leaf,
            "the lock directory owner is not this process's token user, token owner or an \
             owner-eligible token group",
        ));
    }
    dacl::with_dacl(pin, dacl::require_leaf).map_err(at(leaf, "read_leaf_dacl"))?;
    Ok(())
}

/// Requires the profile directory's owner to be `SYSTEM`,
/// `BUILTIN\Administrators`, or a principal this token could itself be.
///
/// Windows gives an object's owner implicit `WRITE_DAC`, so a profile directory
/// owned by another unprivileged account would leave that account able to
/// re-author it whenever it likes - including into a junction.
fn require_parent_owner(handle: &File, path: &Path) -> Result<(), AdapterError> {
    let owner = crate::system::runtime::token_sid::read_owner_sid(handle)
        .map_err(at(path, "read_owner"))?;
    let system = sid::well_known_system_sid().map_err(io_untrusted)?;
    let administrators = sid::well_known_administrators_sid().map_err(io_untrusted)?;
    let eligible = owner::process_owner_eligible_sids().map_err(io_untrusted)?;
    if system.matches(&owner) || administrators.matches(&owner) || eligible.contains(&owner) {
        return Ok(());
    }
    Err(untrusted_profile(
        path,
        "the user profile directory owner is not SYSTEM, BUILTIN\\Administrators or an \
         owner-eligible account of this token, and keeps implicit write-DAC control of it",
    ))
}

fn pin_directory(path: &Path) -> std::io::Result<File> {
    private_directory::pin_directory_no_follow(path, LEAF_ACCESS, LEAF_SHARE)
}

fn require_directory(handle: &File) -> std::io::Result<()> {
    let attributes = handle.metadata()?.file_attributes();
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "the lock directory path is a reparse point",
        ));
    }
    if attributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "the lock directory path is not a directory",
        ));
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn with_create_race<R>(directory: &Path, target: &Path, run: impl FnOnce() -> R) -> R {
    CREATE_RACE.with(|race| {
        let previous = race.replace(Some((directory.to_owned(), target.to_owned())));
        let result = run();
        race.replace(previous);
        result
    })
}

#[cfg(test)]
fn inject_create_race(leaf: &Path) {
    let target = CREATE_RACE.with(|race| {
        let mut race = race.borrow_mut();
        let matches = race.as_ref().is_some_and(|(expected, _)| expected == leaf);
        matches.then(|| race.take()).flatten()
    });
    if let Some((_, target)) = target {
        crate::system::private_file::tests::create_junction(leaf, &target);
    }
}

/// `std::fs::canonicalize` always returns the `\\?\`-prefixed extended-length
/// form on Windows; every path this module builds downstream is compared against
/// `GetFinalPathNameByHandleW`'s output after that same prefix is stripped, so
/// the prefix is stripped exactly once, here, rather than at each comparison.
pub(super) fn strip_extended_prefix(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    PathBuf::from(text.strip_prefix(EXTENDED_LENGTH_PREFIX).unwrap_or(&text))
}

/// The process token, closed on drop.
struct ProcessToken(HANDLE);

impl ProcessToken {
    fn open() -> std::io::Result<Self> {
        let mut token: HANDLE = std::ptr::null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Self(token))
    }
}

impl Drop for ProcessToken {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}
