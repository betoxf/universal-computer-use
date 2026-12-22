use super::{root_paths, session_prefixes, validated_paths};
use crate::system::cursor_overlay::endpoint::{PROTOCOL_VERSION, endpoint_hash, path_for_version};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

fn root() -> &'static Path {
    Path::new("/private/tmp/state")
}

const SESSION: &str = "run-1";

/// A listing-based teardown finds a session's per-agent sockets by prefix, so
/// the prefixes have to cover every version that bound one socket per agent.
#[test]
fn teardown_scans_the_prefix_of_every_older_version() {
    let v2 = format!(
        ".cursor-overlay-{:016x}-",
        endpoint_hash(root(), SESSION, Some("v2"))
    );
    let v3 = format!(
        ".cursor-overlay-{:016x}-",
        endpoint_hash(root(), SESSION, Some("v3"))
    );
    let prefixes = session_prefixes(root(), SESSION);

    assert!(
        prefixes.contains(&v2) && prefixes.contains(&v3) && prefixes.len() == 3,
        "a retired renderer's agents are still this session's to stop, got {prefixes:?}"
    );
}

/// An agent's upgrade must silence the renderer a retired version left on that
/// agent's own socket. It draws on its own, so retiring only the agent-less
/// sockets left the previous cursor on screen for the whole session.
#[test]
fn an_agent_upgrade_retires_that_agents_socket_of_every_per_agent_version() {
    let retired = root_paths(root(), SESSION, Some("agent-a"));

    assert_eq!(
        retired,
        vec![
            path_for_version(root(), SESSION, None, None),
            path_for_version(root(), SESSION, Some("agent-a"), Some("v2")),
            path_for_version(root(), SESSION, None, Some("v2")),
            path_for_version(root(), SESSION, Some("agent-a"), Some("v3")),
            path_for_version(root(), SESSION, None, Some("v3")),
        ]
    );
    for version in ["v2", "v3"] {
        assert!(
            !retired.contains(&path_for_version(
                root(),
                SESSION,
                Some("agent-b"),
                Some(version)
            )),
            "another agent's renderer is not this agent's to retire"
        );
    }
}

/// A session-wide control names no agent, so it retires the agent-less sockets
/// of every retired version and nothing per agent.
#[test]
fn a_session_upgrade_retires_only_the_agent_less_sockets() {
    assert_eq!(
        root_paths(root(), SESSION, None),
        vec![
            path_for_version(root(), SESSION, None, None),
            path_for_version(root(), SESSION, None, Some("v2")),
            path_for_version(root(), SESSION, None, Some("v3")),
        ]
    );
}

/// The socket this build is about to serve on is never a retirement target. A
/// sweep that included it would disable the renderer it is about to start, or
/// retire the one an upgrade just brought up.
#[test]
fn the_socket_this_build_serves_is_never_retired() {
    let live = path_for_version(root(), SESSION, None, Some(PROTOCOL_VERSION));

    for agent in [None, Some("agent-a")] {
        assert!(
            !root_paths(root(), SESSION, agent).contains(&live),
            "the live version must never be a retirement target"
        );
    }
}

fn private_temp_dir() -> std::path::PathBuf {
    let mut template = b"/tmp/ad-rt-XXXXXX\0".to_vec();
    let ptr = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
    assert!(!ptr.is_null(), "mkdtemp failed");
    template.pop();
    std::path::PathBuf::from(String::from_utf8(template).expect("ascii path"))
}

fn bind_private_socket(path: &Path) -> std::os::unix::net::UnixListener {
    let listener = std::os::unix::net::UnixListener::bind(path).expect("bind test socket");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .expect("protect test socket");
    listener
}

/// One invalid retired socket path must not block silencing the remaining
/// retired sockets or abort teardown discovery, while preserving the error.
#[test]
fn an_invalid_retired_socket_still_returns_valid_sockets_and_preserves_the_error() {
    let dir = private_temp_dir();
    let v1 = path_for_version(&dir, SESSION, None, None);
    let v2 = path_for_version(&dir, SESSION, None, Some("v2"));
    let v3 = path_for_version(&dir, SESSION, None, Some("v3"));
    assert_eq!(v1.parent(), Some(dir.as_path()));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&v1)
        .expect("plant invalid v1 entry");
    let v2_listener = bind_private_socket(&v2);
    let v3_listener = bind_private_socket(&v3);

    let (valid, error) = validated_paths(&dir, SESSION, None);
    drop(v2_listener);
    drop(v3_listener);
    std::fs::remove_dir_all(&dir).expect("clean up private temp dir");

    assert_eq!(valid, vec![v2, v3]);
    assert!(error.is_some(), "validation error must be preserved");
}
