use agent_desktop_core::{AdapterError, ErrorCode};
use std::ffi::CString;
use std::os::fd::FromRawFd;
use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};

use super::clipboard_helper_acl::acl_has_mutating_allow;
use super::clipboard_helper_protocol as protocol;
use super::directory_identity::DirectoryIdentity;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HelperIdentity {
    pub(crate) path: std::path::PathBuf,
    device: u64,
    inode: u64,
    owner: u32,
    mode: u32,
    links: u64,
    ancestors: Vec<DirectoryIdentity>,
}

impl HelperIdentity {
    pub(crate) fn discover() -> Result<Self, AdapterError> {
        if let Some(path) = std::env::var_os("AGENT_DESKTOP_MACOS_HELPER_PATH") {
            let path = std::path::PathBuf::from(path);
            if !path.is_absolute() {
                return Err(invalid("Explicit helper path must be absolute"));
            }
            return Self::read(path);
        }
        let mut candidates = Vec::new();
        if let Ok(executable) = std::env::current_exe()
            && let Some(candidate) = colocated_helper(&executable)
        {
            candidates.push(candidate);
        }
        if let Some(image) = super::clipboard_helper_dl::containing_image()
            && let Some(candidate) = colocated_helper(&image)
            && !candidates.contains(&candidate)
        {
            candidates.push(candidate);
        }
        for candidate in candidates {
            match Self::read(candidate) {
                Ok(identity) => return Ok(identity),
                Err(error) if missing(&error) => {}
                Err(error) => return Err(error),
            }
        }
        Err(invalid("No colocated packaged helper was found"))
    }

    pub(crate) fn revalidate(&self) -> Result<(), AdapterError> {
        let current = Self::read(self.path.clone())?;
        if current == *self {
            Ok(())
        } else {
            Err(invalid("Helper filesystem identity changed during launch"))
        }
    }

    /// Opens the helper without following a symlink and proves the open file
    /// descriptor still matches the verified identity, so a replacement in a
    /// shared directory cannot redirect the bytes that get staged. The open is
    /// non-blocking so a FIFO substituted for the helper returns immediately
    /// instead of waiting for a writer before the regular-file check rejects
    /// it; regular-file reads ignore `O_NONBLOCK`.
    pub(crate) fn open_verified(&self) -> Result<std::fs::File, AdapterError> {
        let path = CString::new(self.path.as_os_str().as_bytes())
            .map_err(|_| invalid("Helper path contains an interior NUL byte"))?;
        let fd = unsafe {
            libc::open(
                path.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
            )
        };
        if fd < 0 {
            return Err(invalid_with_kind(
                format!(
                    "{}: {}",
                    self.path.display(),
                    std::io::Error::last_os_error()
                ),
                "clipboard_helper_invalid",
            ));
        }
        let file = unsafe { std::fs::File::from_raw_fd(fd) };
        let metadata = file.metadata().map_err(|error| {
            invalid(format!(
                "Could not inspect helper {}: {error}",
                self.path.display()
            ))
        })?;
        let mode = metadata.mode();
        let euid = unsafe { libc::geteuid() };
        if !metadata.file_type().is_file()
            || metadata.dev() != self.device
            || metadata.ino() != self.inode
            || metadata.uid() != self.owner
            || (metadata.uid() != euid && metadata.uid() != 0)
            || mode != self.mode
            || mode & 0o022 != 0
            || mode & 0o111 == 0
            || metadata.nlink() != self.links
        {
            return Err(invalid("Helper filesystem identity changed during launch"));
        }
        Ok(file)
    }

    /// True when any directory on the helper path is group-writable, so the
    /// verified bytes are staged instead of executing the shared entry.
    pub(crate) fn requires_staging(&self) -> bool {
        self.ancestors
            .iter()
            .any(|directory| directory.mode & GROUP_WRITE != 0)
    }

    pub(crate) fn read(path: std::path::PathBuf) -> Result<Self, AdapterError> {
        if path.file_name().and_then(|name| name.to_str()) != Some(protocol::HELPER_BASENAME) {
            return Err(invalid("Helper path has the wrong packaged basename"));
        }
        let original = std::fs::symlink_metadata(&path).map_err(|error| {
            invalid_with_kind(
                format!("{}: {error}", path.display()),
                if error.kind() == std::io::ErrorKind::NotFound {
                    "clipboard_helper_not_found"
                } else {
                    "clipboard_helper_invalid"
                },
            )
        })?;
        if !original.file_type().is_file() {
            return Err(invalid("Helper must be a regular file, not a symlink"));
        }
        let path = path.canonicalize().map_err(|error| {
            invalid_with_kind(
                format!("{}: {error}", path.display()),
                "clipboard_helper_invalid",
            )
        })?;
        if path.file_name().and_then(|name| name.to_str()) != Some(protocol::HELPER_BASENAME) {
            return Err(invalid(
                "Helper path resolves to the wrong packaged basename",
            ));
        }
        let metadata = std::fs::symlink_metadata(&path).map_err(|error| {
            invalid_with_kind(
                format!("{}: {error}", path.display()),
                "clipboard_helper_invalid",
            )
        })?;
        let mode = metadata.mode();
        let owner = metadata.uid();
        if !metadata.file_type().is_file()
            || (owner != unsafe { libc::geteuid() } && owner != 0)
            || mode & 0o022 != 0
            || mode & 0o111 == 0
            || metadata.nlink() != 1
        {
            return Err(invalid(
                "Helper must be owned by the calling user or root, executable, single-link and without group/world writes",
            ));
        }
        if acl_has_mutating_allow(&path)
            .map_err(|error| invalid(format!("Could not verify helper ACL: {error}")))?
        {
            return Err(invalid("Helper ACL permits another principal to modify it"));
        }
        let mut ancestors = Vec::new();
        let parent = path
            .parent()
            .ok_or_else(|| invalid("Helper has no parent directory"))?;
        for directory in parent.ancestors() {
            let metadata = std::fs::symlink_metadata(directory).map_err(|error| {
                invalid(format!(
                    "Could not verify helper directory {}: {error}",
                    directory.display()
                ))
            })?;
            let owner = metadata.uid();
            let group = metadata.gid();
            let mode = metadata.mode();
            if !metadata.file_type().is_dir()
                || !is_trusted_directory(owner, group, mode, unsafe { libc::geteuid() })
                || acl_has_mutating_allow(directory).map_err(|error| {
                    invalid(format!("Could not verify helper directory ACL: {error}"))
                })?
            {
                return Err(invalid(format!(
                    "Helper path crosses a directory writable by an untrusted principal: {}",
                    directory.display()
                )));
            }
            ancestors.push(DirectoryIdentity {
                path: directory.to_path_buf(),
                device: metadata.dev(),
                inode: metadata.ino(),
                owner,
                group,
                mode,
            });
        }
        Ok(Self {
            path,
            device: metadata.dev(),
            inode: metadata.ino(),
            owner,
            mode,
            links: metadata.nlink(),
            ancestors,
        })
    }
}

const ADMIN_GROUP: u32 = 80;
const STICKY: u32 = 0o1000;
const GROUP_WRITE: u32 = 0o020;
const WORLD_WRITE: u32 = 0o002;

/// A directory on a helper path is trusted when only root, the calling user or
/// the macOS `admin` group, whose members can already become root, can change
/// what it contains. A sticky directory keeps other users from replacing
/// entries they do not own. World write without the sticky bit is never trusted.
pub(crate) fn is_trusted_directory(owner: u32, group: u32, mode: u32, euid: u32) -> bool {
    let sticky = mode & STICKY != 0;
    (owner == 0 || owner == euid)
        && (mode & WORLD_WRITE == 0 || sticky)
        && (mode & GROUP_WRITE == 0 || sticky || group == ADMIN_GROUP)
}

fn colocated_helper(binary: &std::path::Path) -> Option<std::path::PathBuf> {
    let resolved = binary
        .canonicalize()
        .unwrap_or_else(|_| binary.to_path_buf());
    Some(resolved.parent()?.join(protocol::HELPER_BASENAME))
}

fn invalid(detail: impl Into<String>) -> AdapterError {
    invalid_with_kind(detail, "clipboard_helper_invalid")
}

fn invalid_with_kind(detail: impl Into<String>, kind: &str) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionNotSupported,
        "The packaged macOS clipboard helper is missing or invalid",
    )
    .with_platform_detail(detail)
    .with_details(serde_json::json!({
        "kind": kind,
        "helper": protocol::HELPER_BASENAME,
    }))
    .with_disposition(agent_desktop_core::DeliverySemantics::not_delivered())
}

fn missing(error: &AdapterError) -> bool {
    error
        .details
        .as_ref()
        .and_then(|details| details.get("kind"))
        .and_then(serde_json::Value::as_str)
        == Some("clipboard_helper_not_found")
}

#[cfg(test)]
#[path = "clipboard_helper_identity_tests.rs"]
mod tests;
