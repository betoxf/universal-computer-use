use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use super::*;

fn scratch(name: &str) -> PathBuf {
    let name = agent_desktop_core::temporary_file_name(std::ffi::OsStr::new(name));
    let dir = std::env::temp_dir().join(name);
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .expect("exclusive private temporary directory");
    dir
}

#[test]
fn darwin_resolves_private_cache_dir_without_mutating_tmpdir() {
    let before = std::env::var_os("TMPDIR");
    let root = interaction_lock_root().expect("Darwin resolves a lock root");
    assert_eq!(std::env::var_os("TMPDIR"), before);
    assert!(root.ends_with("C"));
    assert!(!root.as_os_str().as_bytes().ends_with(b"/"));
    let meta = std::fs::symlink_metadata(&root).unwrap();
    assert!(meta.is_dir());
    assert_eq!(meta.uid(), unsafe { libc::geteuid() });
    assert_eq!(meta.permissions().mode() & 0o077, 0);
}

#[test]
fn shared_cache_dir_strips_suffix_and_trailing_slash() {
    assert_eq!(
        shared_cache_dir(Path::new("/var/folders/xx/C/agenttest/")),
        Some(PathBuf::from("/var/folders/xx/C"))
    );
    assert_eq!(
        shared_cache_dir(Path::new("/var/folders/xx/C/")),
        Some(PathBuf::from("/var/folders/xx/C"))
    );
    assert_eq!(shared_cache_dir(Path::new("/var/folders/xx/other/")), None);
}

#[test]
fn validate_lock_root_fails_closed_on_errors_and_unsafe_dirs() {
    let uid = unsafe { libc::geteuid() };
    assert!(validate_lock_root(Err(std::io::Error::from_raw_os_error(libc::EIO)), uid).is_err());

    let root = scratch("macos-lock-root");
    let cache = root.join("C");
    std::fs::create_dir(&cache).unwrap();
    std::fs::set_permissions(&cache, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(validate_lock_root(Ok(cache.join("suffix/")), uid).is_err());

    std::fs::remove_dir(&cache).unwrap();
    let target = root.join("target");
    std::fs::create_dir(&target).unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::symlink(&target, &cache).unwrap();
    assert!(validate_lock_root(Ok(PathBuf::from(format!("{}/", cache.display()))), uid).is_err());

    std::fs::remove_dir_all(&root).unwrap();
}
