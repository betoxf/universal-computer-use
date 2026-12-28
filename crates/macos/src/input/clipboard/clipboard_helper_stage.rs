use agent_desktop_core::{AdapterError, ErrorCode};
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use super::clipboard_helper_acl::{
    acl_has_any_other_allow, acl_has_any_other_allow_fd, acl_has_mutating_allow,
};
use super::clipboard_helper_identity::HelperIdentity;
use super::clipboard_helper_protocol as protocol;

const GROUP_WRITE: u32 = 0o020;
const WORLD_WRITE: u32 = 0o002;
const STICKY: u32 = 0o1000;
/// Flags for every open inside the private staging directory. The open is
/// non-blocking so a FIFO in place of a staged entry is rejected by the
/// following metadata read instead of waiting for a peer: a read-only open
/// succeeds at once and a write-only one fails with `ENXIO`, while regular
/// files ignore the flag.
const PRIVATE_FLAGS: i32 = libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;

/// An executable helper path that is safe to spawn: the original path when no
/// shared directory can swap it, or a verified copy inside a private 0o700
/// directory when another principal could rename the entry.
pub(crate) struct PreparedHelper {
    path: PathBuf,
    staged: Option<StagedHelper>,
    original: Option<HelperIdentity>,
}

struct StagedHelper {
    directory: PathBuf,
    device: u64,
    inode: u64,
}

impl PreparedHelper {
    pub(crate) fn from_identity(identity: HelperIdentity) -> Result<Self, AdapterError> {
        let mut source = identity.open_verified()?;
        if !identity.requires_staging() {
            return Ok(Self {
                path: identity.path.clone(),
                staged: None,
                original: Some(identity),
            });
        }
        let directory = private_staging_dir()?;
        match stage_open_file(&mut source, &directory) {
            Ok((path, staged)) => Ok(Self {
                path,
                staged: Some(staged),
                original: None,
            }),
            Err(error) => {
                let _ = std::fs::remove_dir_all(&directory);
                Err(error)
            }
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn revalidate(&self) -> Result<(), AdapterError> {
        if let Some(original) = &self.original {
            return original.revalidate();
        }
        let Some(staged) = &self.staged else {
            return Err(stage_error("Staged helper has no recorded identity"));
        };
        verify_private_directory(&staged.directory)?;
        let file = open_private_file(&self.path)?;
        let metadata = file.metadata().map_err(stage_io)?;
        let euid = unsafe { libc::geteuid() };
        if metadata.file_type().is_file()
            && metadata.dev() == staged.device
            && metadata.ino() == staged.inode
            && metadata.uid() == euid
            && metadata.mode() & 0o777 == 0o700
            && metadata.nlink() == 1
            && !acl_has_any_other_allow_fd(file.as_raw_fd())
        {
            Ok(())
        } else {
            Err(stage_error("Staged helper identity changed during launch"))
        }
    }
}

impl Drop for PreparedHelper {
    fn drop(&mut self) {
        if let Some(staged) = self.staged.take() {
            let _ = std::fs::remove_file(&self.path);
            let _ = std::fs::remove_dir(&staged.directory);
        }
    }
}

fn private_staging_dir() -> Result<PathBuf, AdapterError> {
    let base = staging_base()?;
    for _ in 0..16 {
        let directory = base.join(format!("agent-desktop-helper-{}", random_hex()?));
        match std::fs::DirBuilder::new().mode(0o700).create(&directory) {
            Ok(()) => {
                let verified =
                    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))
                        .map_err(stage_io)
                        .and_then(|()| verify_private_directory(&directory));
                if let Err(error) = verified {
                    let _ = std::fs::remove_dir(&directory);
                    return Err(error);
                }
                return Ok(directory);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(stage_io(error)),
        }
    }
    Err(stage_error(
        "Could not create a unique private helper staging directory",
    ))
}

fn staging_base() -> Result<PathBuf, AdapterError> {
    if let Some(base) = safe_base(&std::env::temp_dir()) {
        return Ok(base);
    }
    if let Ok(root) = agent_desktop_core::session::agent_desktop_dir()
        && std::fs::create_dir_all(&root).is_ok()
        && let Some(base) = safe_base(&root)
    {
        return Ok(base);
    }
    Err(stage_error(
        "No private directory is available to stage the clipboard helper",
    ))
}

/// Resolves `path` to the canonical directory it names and accepts it only
/// when no other principal can add, replace or modify entries anywhere from
/// that directory back to the root. The canonical path is returned so every
/// later step acts on the directory that was validated, not on an alias that
/// can be repointed.
fn safe_base(path: &Path) -> Option<PathBuf> {
    let canonical = std::fs::canonicalize(path).ok()?;
    let euid = unsafe { libc::geteuid() };
    for ancestor in canonical.ancestors() {
        let metadata = std::fs::symlink_metadata(ancestor).ok()?;
        let owner = metadata.uid();
        let mode = metadata.mode();
        if !metadata.file_type().is_dir()
            || (owner != 0 && owner != euid)
            || (mode & (GROUP_WRITE | WORLD_WRITE) != 0 && mode & STICKY == 0)
            || acl_has_mutating_allow(ancestor).ok()?
        {
            return None;
        }
    }
    if acl_has_any_other_allow(&canonical).ok()? {
        return None;
    }
    Some(canonical)
}

fn open_private_file(path: &Path) -> Result<File, AdapterError> {
    OpenOptions::new()
        .read(true)
        .custom_flags(PRIVATE_FLAGS)
        .open(path)
        .map_err(stage_io)
}

fn verify_private_directory(path: &Path) -> Result<(), AdapterError> {
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(PRIVATE_FLAGS | libc::O_DIRECTORY)
        .open(path)
        .map_err(stage_io)?;
    let metadata = directory.metadata().map_err(stage_io)?;
    let euid = unsafe { libc::geteuid() };
    if metadata.file_type().is_dir()
        && metadata.uid() == euid
        && metadata.mode() & 0o777 == 0o700
        && !acl_has_any_other_allow_fd(directory.as_raw_fd())
    {
        return Ok(());
    }
    Err(stage_error(format!(
        "Staging directory {} is writable by another principal",
        path.display()
    )))
}

fn stage_open_file(
    source: &mut File,
    directory: &Path,
) -> Result<(PathBuf, StagedHelper), AdapterError> {
    let expected = source.metadata().map_err(stage_io)?.len();
    let final_path = directory.join(protocol::HELPER_BASENAME);
    let temporary = directory.join(format!(".stage-{}", random_hex()?));
    let mut destination = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(PRIVATE_FLAGS)
        .open(&temporary)
        .map_err(stage_io)?;
    let staged = match std::io::copy(source, &mut destination) {
        Ok(staged) => staged,
        Err(error) => {
            let _ = std::fs::remove_file(&temporary);
            return Err(stage_io(error));
        }
    };
    if staged != expected {
        let _ = std::fs::remove_file(&temporary);
        return Err(stage_error(
            "Staged helper length does not match the verified helper",
        ));
    }
    let metadata = destination.metadata().map_err(stage_io)?;
    let euid = unsafe { libc::geteuid() };
    if !metadata.file_type().is_file()
        || metadata.uid() != euid
        || acl_has_any_other_allow_fd(destination.as_raw_fd())
    {
        drop(destination);
        let _ = std::fs::remove_file(&temporary);
        return Err(stage_error(
            "Staged helper file is writable by another principal",
        ));
    }
    if let Err(error) = destination.set_permissions(std::fs::Permissions::from_mode(0o700)) {
        drop(destination);
        let _ = std::fs::remove_file(&temporary);
        return Err(stage_io(error));
    }
    drop(destination);
    match std::fs::rename(&temporary, &final_path) {
        Ok(()) => Ok((
            final_path,
            StagedHelper {
                directory: directory.to_path_buf(),
                device: metadata.dev(),
                inode: metadata.ino(),
            },
        )),
        Err(error) => {
            let _ = std::fs::remove_file(&temporary);
            Err(stage_io(error))
        }
    }
}

fn random_hex() -> Result<String, AdapterError> {
    let mut bytes = [0_u8; 16];
    if unsafe { getentropy(bytes.as_mut_ptr().cast(), bytes.len()) } != 0 {
        return Err(stage_error(format!(
            "Generate a staging name: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn stage_io(error: std::io::Error) -> AdapterError {
    stage_error(error.to_string())
}

fn stage_error(detail: impl Into<String>) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionNotSupported,
        "The packaged macOS clipboard helper could not be staged",
    )
    .with_platform_detail(detail)
    .with_details(serde_json::json!({
        "kind": "clipboard_helper_staging_failed",
        "helper": protocol::HELPER_BASENAME,
    }))
    .with_disposition(agent_desktop_core::DeliverySemantics::not_delivered())
}

unsafe extern "C" {
    fn getentropy(buffer: *mut std::ffi::c_void, length: usize) -> i32;
}

#[cfg(test)]
#[path = "clipboard_helper_stage_tests.rs"]
mod tests;
