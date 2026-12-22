use super::*;
use std::os::unix::fs::PermissionsExt;

#[test]
fn long_state_root_uses_a_short_deterministic_socket_path() {
    let root = Path::new("/private/tmp").join("deep".repeat(40));
    let first = path_for_root(&root, "run-1", None);
    let second = path_for_root(&root, "run-1", None);

    assert_eq!(first, second);
    assert_eq!(first.parent(), Some(private_fallback_root().as_path()));
    assert!(first.as_os_str().as_bytes().len() < 100);
}

#[test]
fn private_directory_is_owner_matched_and_mode_restricted() {
    let directory = std::env::temp_dir().join(format!(
        "agent-desktop-endpoint-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir(&directory);
    std::fs::create_dir(&directory).expect("create test directory");
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o755))
        .expect("make test directory permissive");
    assert!(ensure_private_directory(&directory).is_err());
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))
        .expect("protect test directory");

    ensure_private_directory(&directory).expect("restrict test directory");
    let metadata = std::fs::symlink_metadata(&directory).expect("read test directory");
    assert!(metadata.file_type().is_dir());
    assert_eq!(metadata.uid(), unsafe { libc::geteuid() });
    assert_eq!(metadata.mode() & 0o777, 0o700);
    std::fs::remove_dir(&directory).expect("remove test directory");
}

#[test]
fn protocol_generation_uses_a_distinct_socket() {
    let root = Path::new("/private/tmp/state");

    assert_ne!(
        path_for_root(root, "run-1", None),
        path_for_root(root, "run-1", Some("agent-a"))
    );
}

#[test]
fn named_endpoints_are_distinct_and_session_prefixed() {
    let root = Path::new("/private/tmp/state");
    let first = path_for_root(root, "run-1", Some("agent-a"));
    let second = path_for_root(root, "run-1", Some("agent-b"));
    assert_ne!(first, second);
    let session_prefix = format!(
        ".cursor-overlay-{:016x}-",
        endpoint_hash(root, "run-1", Some(PROTOCOL_VERSION))
    );
    for endpoint in [&first, &second] {
        let name = endpoint.file_name().unwrap().to_string_lossy();
        assert!(name.starts_with(&session_prefix), "{name}");
    }
}

#[test]
fn protocol_version_is_a_valid_agent_id_without_colliding_with_default() {
    let root = Path::new("/private/tmp/state");
    assert_ne!(
        path_for_root(root, "run-1", None),
        path_for_root(root, "run-1", Some(PROTOCOL_VERSION))
    );
}

fn bind_private_socket(path: &Path) -> std::os::unix::net::UnixListener {
    let listener = std::os::unix::net::UnixListener::bind(path).expect("bind test socket");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .expect("protect test socket");
    listener
}

#[test]
fn socket_validation_uses_the_shared_ownership_predicate() {
    let directory = std::env::temp_dir().join(format!("ae-p{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir(&directory).expect("create predicate directory");
    let missing = directory.join("missing.sock");
    let regular = directory.join("regular.sock");
    std::fs::write(&regular, "probe").expect("write probe file");
    let link = directory.join("link.sock");
    std::os::unix::fs::symlink(&regular, &link).expect("link probe file");
    let socket = directory.join("live.sock");
    let listener = bind_private_socket(&socket);
    assert!(!is_private_socket(&missing));
    assert!(validate_socket_path(&missing).is_ok());
    for path in [&regular, &link, &directory] {
        assert!(!is_private_socket(path));
        assert!(validate_socket_path(path).is_err());
    }
    assert!(is_private_socket(&socket));
    assert!(validate_socket_path(&socket).is_ok());
    drop(listener);
    std::fs::remove_dir_all(&directory).expect("remove predicate directory");
}

#[test]
fn teardown_discovers_retired_sockets_while_startup_keeps_the_versioned_one() {
    let root = std::env::temp_dir().join(format!("ae-d{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("create teardown root");
    let current = path_for_root(&root, "run-1", None);
    let legacy = path_for_version(&root, "run-1", None, None);
    let v3 = path_for_version(&root, "run-1", None, Some("v3"));
    assert_ne!(legacy, current);
    let legacy_name = legacy.file_name().unwrap().to_string_lossy().into_owned();
    let legacy_hash = legacy_name
        .strip_prefix(".cursor-overlay-")
        .and_then(|value| value.strip_suffix(".sock"))
        .expect("legacy socket name");
    assert_eq!(legacy_hash.len(), 16, "{legacy_name}");
    assert!(legacy_hash.bytes().all(|byte| byte.is_ascii_hexdigit()));
    let current_listener = bind_private_socket(&current);
    let legacy_listener = bind_private_socket(&legacy);
    let v3_listener = bind_private_socket(&v3);
    let (paths, error) = discover_for_root(&root, "run-1").expect("discover session sockets");
    assert!(error.is_none());
    assert!(paths.contains(&current), "{paths:?}");
    assert!(paths.contains(&legacy), "{paths:?}");
    assert!(paths.contains(&v3), "{paths:?}");
    drop(current_listener);
    drop(legacy_listener);
    drop(v3_listener);
    std::fs::remove_dir_all(&root).expect("remove teardown root");
}

#[test]
fn partial_listing_keeps_sockets_but_reports_unconfirmed_teardown() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let directory = std::env::temp_dir().join(format!("ae-s{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    let listed = directory.join("l");
    let blocked = directory.join("b");
    std::fs::create_dir_all(&listed).expect("create listed directory");
    std::fs::create_dir_all(&blocked).expect("create blocked directory");
    let prefix = ".co-0123abcd-";
    let socket = listed.join(format!("{prefix}0011223344556677.sock"));
    let listener = bind_private_socket(&socket);
    let decoy = listed.join(format!("{prefix}aabbccddeeff0011.sock"));
    std::fs::write(&decoy, "probe").expect("write decoy file");
    std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o000))
        .expect("block directory listing");
    let (paths, error) = collect_session_sockets(&[listed, blocked.clone()], prefix);
    std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o700))
        .expect("restore blocked directory");
    assert!(!paths.contains(&decoy));
    assert_eq!(paths, vec![socket]);
    assert!(error.is_some());
    drop(listener);
    std::fs::remove_dir_all(&directory).expect("remove scan directory");
}

#[test]
fn invalid_retired_socket_keeps_healthy_sockets_and_reports_first_error() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let root = PathBuf::from("/tmp").join(format!("ae-i{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("create teardown root");
    let current = path_for_root(&root, "run-1", None);
    let per_agent = path_for_root(&root, "run-1", Some("agent-a"));
    let retired = path_for_version(&root, "run-1", None, Some("v3"));
    std::fs::write(&retired, "probe").expect("write invalid retired socket");
    let current_listener = bind_private_socket(&current);
    let per_agent_listener = bind_private_socket(&per_agent);
    let (paths, error) = discover_for_root(&root, "run-1").expect("discover session sockets");
    assert!(paths.contains(&current), "{paths:?}");
    assert!(paths.contains(&per_agent), "{paths:?}");
    assert!(!paths.contains(&retired), "{paths:?}");
    assert!(error.is_some());
    drop(current_listener);
    drop(per_agent_listener);
    std::fs::remove_dir_all(&root).expect("remove teardown root");
}
