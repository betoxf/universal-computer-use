//! Per-component reparse-point rejection and creation-time DACLs for
//! private-file paths.
//!
//! A junction is creatable by an unprivileged user without
//! `SeCreateSymbolicLinkPrivilege`, and one planted on a private path
//! redirects where the product writes — no ACL on the intended destination
//! prevents a write that never reaches it. Every component of a write path is
//! therefore opened with `FILE_FLAG_OPEN_REPARSE_POINT` (never following the
//! link) and refused if it carries `FILE_ATTRIBUTE_REPARSE_POINT`. This is
//! the Windows analogue of the unix per-component symlink rejection in core's
//! `private_file_parent.rs`, and it restores the check the deleted v0.5.0
//! layer carried. Reads guard only the leaf, exactly as the unix baseline's
//! `O_NOFOLLOW` does.
//!
//! Every component this walk creates is created with the private DACL
//! already applied, so no component — root, intermediate, or leaf — ever
//! exists with an ACE inherited from a redirected state root. A component
//! that appears between the walk's open and its create, or that already
//! exists below a component this walk created, is the one case where the
//! attributes alone would have to be believed: from the first component the
//! walk is responsible for downward, every directory is required to be owned
//! by this token and to carry the protected private DACL. Ancestors above the
//! configured state root (`C:\Users\user`, `%TEMP%`) are never re-validated,
//! because they are not this tool's to own.

use std::fs::{File, OpenOptions};
use std::io::ErrorKind;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, READ_CONTROL,
};

use super::dacl;
use super::owner;
use super::{invalid_input, permission_denied};
use crate::system::private_directory;

/// Access the pin handles request. `FILE_LIST_DIRECTORY` is a read-data right,
/// and only a read/write/delete data access makes a handle participate in
/// Windows share-access enforcement: an attribute-only handle is exempt from
/// `IoCheckShareAccess`, imposes no sharing constraint, and would let a
/// DELETE/rename of the pinned directory through despite the narrowed share
/// mode. `FILE_READ_ATTRIBUTES` rides along so the same handle can verify the
/// directory attributes without a second open.
pub(super) const DIRECTORY_PIN_ACCESS: u32 = FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES;

/// Access for a component this walk is responsible for: the pin rights plus
/// `READ_CONTROL`, without which the owner and DACL read-back that validates
/// it would be refused. An ancestor above the private boundary keeps the pin
/// rights alone, and is never inspected.
const PRIVATE_COMPONENT_ACCESS: u32 = DIRECTORY_PIN_ACCESS | READ_CONTROL;

const DIRECTORY_PIN_SHARE: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE;

#[derive(Clone, Copy, PartialEq, Eq)]
enum MissingComponents {
    Create,
    Reject,
}

#[cfg(test)]
type CompetingCreation = (PathBuf, Box<dyn FnOnce(&Path)>);

#[cfg(test)]
thread_local! {
    static COMPETING_CREATION: std::cell::RefCell<Option<CompetingCreation>> =
        const { std::cell::RefCell::new(None) };
}

/// Test-only seam: race the walk's own create for `path` with `plant`, so a
/// test can prove that a directory this tool did not author cannot sit below
/// the private boundary.
#[cfg(test)]
pub(crate) fn with_competing_creation<R>(
    path: &Path,
    plant: impl FnOnce(&Path) + 'static,
    run: impl FnOnce() -> R,
) -> R {
    COMPETING_CREATION
        .with(|slot| *slot.borrow_mut() = Some((path.to_path_buf(), Box::new(plant))));
    let result = run();
    COMPETING_CREATION.with(|slot| *slot.borrow_mut() = None);
    result
}

#[cfg(test)]
fn inject_competing_creation(path: &Path) {
    let plant = COMPETING_CREATION.with(|slot| {
        let mut slot = slot.borrow_mut();
        let matches = slot.as_ref().is_some_and(|(expected, _)| expected == path);
        matches.then(|| slot.take()).flatten()
    });
    if let Some((_, plant)) = plant {
        plant(path);
    }
}

/// A retained no-follow handle on every directory from the root down to the
/// operation's parent. Each handle is opened without `FILE_SHARE_DELETE`, so
/// while the guard lives none of the pinned directories can be renamed or
/// deleted and none of their names can be reassigned to a junction. Holding
/// the whole chain across the create, write, and `ReplaceFileW` that follow
/// forces every later path-based re-resolution to land on the same validated
/// directories, closing the check-to-use window in which an attacker could
/// swap a validated ancestor for a junction and redirect the private write.
/// The handles are read-only ballast kept alive solely for that pin; the
/// field is intentionally never read after construction.
pub(super) struct PinnedDirectoryChain {
    _handles: Vec<File>,
}

pub(super) fn ensure_private_directory_chain(path: &Path) -> std::io::Result<PinnedDirectoryChain> {
    private_directory_chain(path, MissingComponents::Create)
}

pub(super) fn require_private_directory_chain(
    path: &Path,
) -> std::io::Result<PinnedDirectoryChain> {
    private_directory_chain(path, MissingComponents::Reject)
}

fn private_directory_chain(
    path: &Path,
    missing: MissingComponents,
) -> std::io::Result<PinnedDirectoryChain> {
    let check = || {
        let chain = walk_directory_components(path, missing)?;
        let directory = open_directory_no_follow(path, FILE_READ_ATTRIBUTES | READ_CONTROL)?;
        require_verified_directory(&directory)?;
        owner::require_actual_owner_by_eligible_principal(&directory, "private file parent")?;
        dacl::ensure_protected_private(&directory, path, true)?;
        Ok(chain)
    };
    check().map_err(|error| super::privacy_error(path, error))
}

fn walk_directory_components(
    path: &Path,
    missing: MissingComponents,
) -> std::io::Result<PinnedDirectoryChain> {
    let mut current = PathBuf::new();
    let mut handles = Vec::new();
    let mut inside_private_root = false;
    for component in path.components() {
        match component {
            Component::CurDir => continue,
            Component::ParentDir => {
                return Err(invalid_input(
                    "private file parent must not contain parent traversal",
                ));
            }
            Component::Prefix(prefix) => {
                current.push(prefix.as_os_str());
                continue;
            }
            Component::RootDir | Component::Normal(_) => current.push(component.as_os_str()),
        }
        let (directory, entered_private_root) =
            pin_directory_component(&current, missing, inside_private_root)?;
        inside_private_root |= entered_private_root;
        if inside_private_root {
            require_private_component(&directory)?;
        }
        handles.push(directory);
    }
    Ok(PinnedDirectoryChain { _handles: handles })
}

fn pin_directory_component(
    component_path: &Path,
    missing: MissingComponents,
    inside_private_root: bool,
) -> std::io::Result<(File, bool)> {
    let access = if inside_private_root {
        PRIVATE_COMPONENT_ACCESS
    } else {
        DIRECTORY_PIN_ACCESS
    };
    match open_directory_no_follow(component_path, access) {
        Ok(directory) => {
            require_verified_directory(&directory)?;
            Ok((directory, false))
        }
        Err(error)
            if error.kind() == ErrorKind::NotFound && missing == MissingComponents::Create =>
        {
            #[cfg(test)]
            inject_competing_creation(component_path);
            let acl = dacl::directory_protected_acl()?;
            private_directory::create_protected(component_path, &acl)?;
            let directory = open_directory_no_follow(component_path, PRIVATE_COMPONENT_ACCESS)?;
            require_verified_directory(&directory)?;
            Ok((directory, true))
        }
        Err(error) => Err(error),
    }
}

/// Requires a component this walk is responsible for to be owned by this
/// token and to carry the protected private DACL. A component that appears
/// between the open and the create is validated here rather than believed on
/// its attributes, so losing that race cannot place a directory this tool
/// never authored in the middle of the private tree.
fn require_private_component(directory: &File) -> std::io::Result<()> {
    owner::require_actual_owner_by_eligible_principal(directory, "a private directory")?;
    dacl::require_protected_private(directory)
}

pub(super) fn open_directory_no_follow(path: &Path, access: u32) -> std::io::Result<File> {
    private_directory::pin_directory_no_follow(path, access, DIRECTORY_PIN_SHARE)
}

fn require_verified_directory(directory: &File) -> std::io::Result<()> {
    let attributes = handle_attributes(directory)?;
    require_not_reparse_point(attributes, "private file path component is a reparse point")?;
    if attributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Err(permission_denied(
            "private file path component must be a directory",
        ));
    }
    Ok(())
}

pub(super) fn open_leaf_regular_no_follow(
    path: &Path,
    options: &mut OpenOptions,
    what: &str,
) -> std::io::Result<File> {
    options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    let file = options.open(private_directory::verbatim_path(path)?)?;
    require_regular_leaf(&file, what)?;
    Ok(file)
}

pub(super) fn open_leaf_for_validation(path: &Path, what: &str) -> std::io::Result<File> {
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | READ_CONTROL)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(private_directory::verbatim_path(path)?)?;
    require_regular_leaf(&file, what)?;
    Ok(file)
}

pub(super) fn require_regular_leaf(file: &File, what: &str) -> std::io::Result<()> {
    let attributes = handle_attributes(file)?;
    require_not_reparse_point(attributes, format!("{what} is a reparse point"))?;
    if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
        return Err(permission_denied(format!("{what} is not a regular file")));
    }
    Ok(())
}

/// Whether the existing directory at `path` is owned by a principal this
/// process's token could have produced as an owner. The directory is opened
/// without following a reparse point, and a reparse point or a non-directory
/// is an error, never an answer.
pub(super) fn directory_owned_by_eligible_principal(path: &Path) -> std::io::Result<bool> {
    let directory = open_directory_no_follow(path, FILE_READ_ATTRIBUTES | READ_CONTROL)?;
    require_verified_directory(&directory)?;
    owner::directory_owner_is_eligible(&directory)
}

pub(super) fn require_verified_lease_directory(directory: &File) -> std::io::Result<()> {
    require_verified_directory(directory)
}

fn require_not_reparse_point(attributes: u32, message: impl Into<String>) -> std::io::Result<()> {
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(permission_denied(message));
    }
    Ok(())
}

fn handle_attributes(file: &File) -> std::io::Result<u32> {
    Ok(file.metadata()?.file_attributes())
}
