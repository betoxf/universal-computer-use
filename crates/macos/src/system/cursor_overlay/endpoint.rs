use agent_desktop_core::{AdapterError, ErrorCode, session};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};

pub(super) const PROTOCOL_VERSION: &str = "v4";

pub(super) fn path(session_id: &str, agent_id: Option<&str>) -> Result<PathBuf, AdapterError> {
    let root = session::agent_desktop_dir()
        .map_err(|error| AdapterError::new(ErrorCode::InvalidArgs, error.to_string()))?;
    let path = path_for_root(&root, session_id, agent_id);
    ensure_socket_parent(&path)?;
    validate_socket_path(&path)?;
    Ok(path)
}

pub(super) fn lock_path() -> Result<PathBuf, AdapterError> {
    let root = session::agent_desktop_dir()
        .map_err(|error| AdapterError::new(ErrorCode::InvalidArgs, error.to_string()))?;
    Ok(root.join(".cursor-overlay-start.lock"))
}

fn path_for_root(root: &Path, session_id: &str, agent_id: Option<&str>) -> PathBuf {
    path_for_version(root, session_id, agent_id, Some(PROTOCOL_VERSION))
}

/// The socket path one protocol version answers on, so a retired version's
/// path is derived by the same naming rule rather than by a second copy of it.
pub(super) fn path_for_version(
    root: &Path,
    session_id: &str,
    agent_id: Option<&str>,
    version: Option<&str>,
) -> PathBuf {
    let name = match agent_id {
        Some(agent_id) => format!(
            ".cursor-overlay-{:016x}-{:016x}.sock",
            endpoint_hash(root, session_id, version),
            endpoint_hash(root, agent_id, Some("agent")),
        ),
        None => format!(
            ".cursor-overlay-{:016x}.sock",
            endpoint_hash(root, session_id, version)
        ),
    };
    socket_for_name(root, name)
}

fn socket_for_name(root: &Path, name: String) -> PathBuf {
    let path = root.join(&name);
    if path.as_os_str().as_bytes().len() < 100 {
        path
    } else {
        private_fallback_root().join(name)
    }
}

fn private_fallback_root() -> PathBuf {
    PathBuf::from("/tmp").join(format!("agent-desktop-{}", unsafe { libc::geteuid() }))
}

pub(super) fn ensure_socket_parent(path: &Path) -> Result<(), AdapterError> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    if parent != private_fallback_root() {
        return Ok(());
    }
    ensure_private_directory(parent)
}

fn ensure_private_directory(parent: &Path) -> Result<(), AdapterError> {
    let mut builder = std::fs::DirBuilder::new();
    builder.mode(0o700);
    match builder.create(parent) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => {
            return Err(AdapterError::internal(
                "Could not create the private cursor overlay socket directory",
            )
            .with_platform_detail(error.to_string()));
        }
    }
    if !validate_private_directory(parent)? {
        return Err(AdapterError::internal(
            "Cursor overlay socket directory is missing",
        ));
    }
    Ok(())
}

fn validate_private_directory(parent: &Path) -> Result<bool, AdapterError> {
    let metadata = match std::fs::symlink_metadata(parent) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(AdapterError::internal(
                "Could not verify the cursor overlay socket directory",
            )
            .with_platform_detail(error.to_string()));
        }
    };
    if !metadata.file_type().is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
    {
        return Err(AdapterError::internal(
            "Cursor overlay socket directory is not private to the current user",
        ));
    }
    Ok(true)
}

pub(super) fn validate_socket_path(path: &Path) -> Result<bool, AdapterError> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(
                AdapterError::internal("Could not verify the cursor overlay socket")
                    .with_platform_detail(error.to_string()),
            );
        }
    }
    if !is_private_socket(path) {
        return Err(AdapterError::internal(
            "Cursor overlay socket is not owned by the current user",
        ));
    }
    Ok(true)
}

fn is_private_socket(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| {
        !metadata.file_type().is_symlink()
            && metadata.file_type().is_socket()
            && metadata.uid() == unsafe { libc::geteuid() }
            && metadata.mode() & 0o077 == 0
    })
}

pub(super) fn discover(
    session_id: &str,
) -> Result<(Vec<PathBuf>, Option<AdapterError>), AdapterError> {
    let root = session::agent_desktop_dir()
        .map_err(|error| AdapterError::new(ErrorCode::InvalidArgs, error.to_string()))?;
    discover_for_root(&root, session_id)
}

/// Lists every private socket a live renderer for the session can be behind,
/// including the sockets retired protocol versions may still answer on. Only
/// teardown calls this.
fn discover_for_root(
    root: &Path,
    session_id: &str,
) -> Result<(Vec<PathBuf>, Option<AdapterError>), AdapterError> {
    let prefixes = super::retire::session_prefixes(root, session_id);
    let fallback = private_fallback_root();
    let mut first_error = None;
    let mut paths = Vec::new();
    let expected = path_for_root(root, session_id, None);
    match ensure_socket_parent(&expected).and_then(|()| validate_socket_path(&expected)) {
        Ok(true) => paths.push(expected),
        Ok(false) => {}
        Err(error) => {
            first_error.get_or_insert(error);
        }
    }
    let (retired, retired_error) = super::retire::validated_paths(root, session_id, None);
    paths.extend(retired);
    first_error = first_error.or(retired_error);
    let needs_fallback =
        path_for_root(root, session_id, Some("agent")).parent() == Some(fallback.as_path());
    let directories = if needs_fallback {
        match validate_private_directory(&fallback) {
            Ok(true) => vec![root.to_path_buf(), fallback],
            Ok(false) => vec![root.to_path_buf()],
            Err(error) => {
                first_error.get_or_insert(error);
                vec![root.to_path_buf()]
            }
        }
    } else {
        vec![root.to_path_buf()]
    };
    let mut listing_error = None;
    for prefix in &prefixes {
        let (mut scanned, error) = collect_session_sockets(&directories, prefix);
        paths.append(&mut scanned);
        listing_error = listing_error.or(error);
    }
    paths.sort();
    paths.dedup();
    if let Some(detail) = listing_error {
        first_error.get_or_insert_with(|| {
            AdapterError::internal(
                "Cursor overlay socket directory could not be fully listed; teardown was not confirmed",
            )
            .with_platform_detail(detail)
        });
    }
    Ok((paths, first_error))
}

fn collect_session_sockets(
    directories: &[PathBuf],
    prefix: &str,
) -> (Vec<PathBuf>, Option<String>) {
    let mut paths = Vec::new();
    let mut listing_error: Option<String> = None;
    for directory in directories {
        let entries = match std::fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) => {
                tracing::warn!("cursor overlay sockets could not be listed");
                if listing_error.is_none() {
                    listing_error = Some(error.to_string());
                }
                continue;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    tracing::warn!("cursor overlay socket entry could not be read");
                    if listing_error.is_none() {
                        listing_error = Some(error.to_string());
                    }
                    continue;
                }
            };
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let suffix = name
                .strip_prefix(prefix)
                .and_then(|value| value.strip_suffix(".sock"));
            if suffix.is_some_and(|value| {
                value.len() == 16 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
            }) && is_private_socket(&entry.path())
            {
                paths.push(entry.path());
            }
        }
    }
    paths.sort();
    paths.dedup();
    (paths, listing_error)
}

pub(super) fn endpoint_hash(root: &Path, session_id: &str, protocol: Option<&str>) -> u64 {
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in root
        .as_os_str()
        .as_bytes()
        .iter()
        .chain(session_id.as_bytes())
        .chain(protocol.into_iter().flat_map(str::as_bytes))
    {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

#[cfg(test)]
#[path = "endpoint_tests.rs"]
mod tests;
