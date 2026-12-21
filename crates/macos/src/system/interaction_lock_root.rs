use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use agent_desktop_core::{AdapterError, ErrorCode};

/// Resolves the lock root from Darwin's per-user cache directory at its shared
/// `/C` component so sandboxes and `DIRHELPER_USER_DIR_SUFFIX` share one lock
/// without touching `TMPDIR`. Fails closed on any lookup error so processes of
/// one user never split onto `/tmp`.
pub(crate) fn interaction_lock_root() -> Result<PathBuf, AdapterError> {
    let uid = unsafe { libc::geteuid() };
    validate_lock_root(darwin_cache_dir(), uid)
        .map_err(|detail| AdapterError::new(ErrorCode::Internal, detail).unsent())
}

fn validate_lock_root(
    resolved: Result<PathBuf, std::io::Error>,
    uid: u32,
) -> Result<PathBuf, String> {
    let path =
        resolved.map_err(|err| format!("Could not resolve the per-user cache directory: {err}"))?;
    let base = shared_cache_dir(&path)
        .ok_or_else(|| format!("Darwin cache path {} has no /C component", path.display()))?;
    let meta = std::fs::symlink_metadata(&base).map_err(|err| {
        format!(
            "Could not inspect per-user cache directory {}: {err}",
            base.display()
        )
    })?;
    if !meta.is_dir() || meta.uid() != uid || meta.permissions().mode() & 0o077 != 0 {
        return Err(format!(
            "Per-user cache directory {} is not a private user-owned directory",
            base.display()
        ));
    }
    Ok(base)
}

fn darwin_cache_dir() -> Result<PathBuf, std::io::Error> {
    let mut buf = vec![0u8; libc::PATH_MAX as usize];
    unsafe { *libc::__error() = 0 };
    let written = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_CACHE_DIR,
            buf.as_mut_ptr().cast(),
            buf.len(),
        )
    };
    if written == 0 {
        let err = std::io::Error::last_os_error();
        return Err(if err.raw_os_error().unwrap_or(0) == 0 {
            std::io::Error::other("confstr returned 0")
        } else {
            err
        });
    }
    if written > buf.len() {
        return Err(std::io::Error::from_raw_os_error(libc::EINVAL));
    }
    buf.truncate(written - 1);
    Ok(PathBuf::from(OsString::from_vec(buf)))
}

fn shared_cache_dir(path: &Path) -> Option<PathBuf> {
    let bytes = path.as_os_str().as_bytes();
    let end = bytes
        .windows(3)
        .position(|window| window == b"/C/")
        .map(|index| index + 2)
        .or_else(|| bytes.ends_with(b"/C").then_some(bytes.len()))?;
    Some(PathBuf::from(OsString::from_vec(bytes[..end].to_vec())))
}

#[cfg(test)]
#[path = "interaction_lock_root_tests.rs"]
mod tests;
