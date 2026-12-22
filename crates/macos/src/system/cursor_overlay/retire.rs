//! The sockets a retired protocol version may still be answering on.
//!
//! The socket path hashes the protocol version, so a renderer left by an
//! earlier build is not merely out of date — it is unreachable: every control
//! this build sends goes to a name it does not serve, and the session-manifest
//! watch does not help because the session has not ended. Without this ledger
//! and the pass that reads it, nothing in the product takes that window off
//! screen after an upgrade.
//!
//! Which versions are stale is not guessed from the running processes. The
//! ledger already knows the answer and a socket path is a pure function of it.

use agent_desktop_core::{AdapterError, ErrorCode, session};
use std::path::{Path, PathBuf};

use super::endpoint;

/// One protocol version older than this build's, and whether its renderers
/// also bound one socket per agent.
struct RetiredVersion {
    version: Option<&'static str>,
    per_agent: bool,
}

/// Every retired protocol version, oldest first: the unversioned first one,
/// which bound one socket per session, then `v2`, which added one socket per
/// agent, then `v3`, which carried `arrival`. `v4` displaced `v3` for
/// `rest_ms`, so a renderer left running under any earlier version still draws
/// and all of them have to be reached.
const RETIRED_VERSIONS: [RetiredVersion; 3] = [
    RetiredVersion {
        version: None,
        per_agent: false,
    },
    RetiredVersion {
        version: Some("v2"),
        per_agent: true,
    },
    RetiredVersion {
        version: Some("v3"),
        per_agent: true,
    },
];

/// Every socket path a retired version would serve this session on: each one's
/// agent-less socket and, where that version bound one socket per agent, the
/// socket of `agent_id`. Missing the per-agent one left the previous cursor
/// drawing for the session's whole life, because that renderer draws alone.
///
/// Each path is validated independently so one corrupted retired path never
/// prevents silencing the rest or discovering live sockets; the first
/// validation error is preserved for callers that report incomplete teardown.
pub(super) fn paths(
    session_id: &str,
    agent_id: Option<&str>,
) -> Result<(Vec<PathBuf>, Option<AdapterError>), AdapterError> {
    let root = session::agent_desktop_dir()
        .map_err(|error| AdapterError::new(ErrorCode::InvalidArgs, error.to_string()))?;
    Ok(validated_paths(&root, session_id, agent_id))
}

/// The retired socket paths under `root` that validate as private, plus the
/// first validation error, for callers that already know the state directory.
pub(super) fn validated_paths(
    root: &Path,
    session_id: &str,
    agent_id: Option<&str>,
) -> (Vec<PathBuf>, Option<AdapterError>) {
    let mut valid = Vec::new();
    let mut first_error = None;
    for path in root_paths(root, session_id, agent_id) {
        let checked = endpoint::ensure_socket_parent(&path)
            .and_then(|()| endpoint::validate_socket_path(&path));
        match checked {
            Ok(true) => valid.push(path),
            Ok(false) => {}
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    (valid, first_error)
}

fn root_paths(root: &Path, session_id: &str, agent_id: Option<&str>) -> Vec<PathBuf> {
    let mut paths = Vec::with_capacity(RETIRED_VERSIONS.len() + 1);
    for retired in RETIRED_VERSIONS {
        if let Some(agent_id) = agent_id.filter(|_| retired.per_agent) {
            paths.push(endpoint::path_for_version(
                root,
                session_id,
                Some(agent_id),
                retired.version,
            ));
        }
        paths.push(endpoint::path_for_version(
            root,
            session_id,
            None,
            retired.version,
        ));
    }
    paths
}

/// The agent socket prefixes of this build and of every retired version that
/// bound one socket per agent, because discovery is how teardown finds the
/// per-agent sockets whose ids it was never told.
pub(super) fn session_prefixes(root: &Path, session_id: &str) -> Vec<String> {
    std::iter::once(Some(endpoint::PROTOCOL_VERSION))
        .chain(
            RETIRED_VERSIONS
                .iter()
                .filter(|retired| retired.per_agent)
                .map(|retired| retired.version),
        )
        .map(|version| {
            format!(
                ".cursor-overlay-{:016x}-",
                endpoint::endpoint_hash(root, session_id, version)
            )
        })
        .collect()
}

#[cfg(test)]
#[path = "retired_tests.rs"]
mod tests;
