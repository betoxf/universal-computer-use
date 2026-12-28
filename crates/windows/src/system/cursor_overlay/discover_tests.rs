use super::{matching_pipes, session_endpoints};
use crate::system::cursor_overlay::pipe_name::{
    PROTOCOL_GENERATIONS, pipe_name_for_generation, retired_session_prefixes, session_prefixes,
};
use std::path::Path;

/// Deliberately not shaped like a home directory: the privacy scan reads
/// `C:\Users\<name>` as an operator identity wherever it appears, and an
/// endpoint hashes whatever root it is handed.
fn root() -> &'static Path {
    Path::new(r"C:\ProgramData\agent-desktop-fixture")
}

const SESSION: &str = "s0000001";

/// A session with nothing running still names the endpoint each generation
/// would answer on without an agent. A teardown that skipped one would leave
/// the renderer left by that generation drawing, which is the whole point of
/// widening it.
#[test]
fn every_generations_agentless_endpoint_is_always_a_target() {
    let found = session_endpoints(root(), SESSION);

    for generation in PROTOCOL_GENERATIONS {
        assert!(
            found.contains(&pipe_name_for_generation(root(), SESSION, None, generation)),
            "the {generation} agent-less endpoint must be reachable whether or not anything answered a listing"
        );
    }
}

/// The prefixes are what discovery matches on, so they have to be the prefixes
/// the per-agent names actually carry, in every generation the ledger holds.
/// If these drifted apart, a listing would match nothing and a disable would
/// silently stop only the agent-less cursor while every agent kept drawing.
#[test]
fn every_agent_endpoint_begins_with_the_prefix_discovery_looks_for() {
    let prefixes = session_prefixes(root(), SESSION);

    for generation in PROTOCOL_GENERATIONS {
        for agent in ["a", "agent-b", "subagent-00000003"] {
            let name = pipe_name_for_generation(root(), SESSION, Some(agent), generation);
            let bare = name
                .strip_prefix(r"\\.\pipe\")
                .expect("an endpoint is a pipe name");
            assert!(
                prefixes
                    .iter()
                    .any(|prefix| bare.starts_with(prefix.as_str())),
                "agent endpoint {bare} does not carry a prefix discovery matches on"
            );
        }
    }
}

/// Another session's agent must not be swept by this session's teardown. The
/// prefix carries the state root and the session, so it cannot match.
#[test]
fn another_sessions_agents_do_not_carry_this_sessions_prefix() {
    let prefixes = session_prefixes(root(), SESSION);

    for generation in PROTOCOL_GENERATIONS {
        let foreign = pipe_name_for_generation(root(), "s0000002", Some("a"), generation);
        let bare = foreign
            .strip_prefix(r"\\.\pipe\")
            .expect("an endpoint is a pipe name");
        assert!(
            !prefixes
                .iter()
                .any(|prefix| bare.starts_with(prefix.as_str())),
            "a disable for one session would have reached another session's agent"
        );
    }
}

#[test]
fn retired_discovery_matches_only_per_agent_pipes_of_retired_generations() {
    let retired_generations = &PROTOCOL_GENERATIONS[..PROTOCOL_GENERATIONS.len() - 1];
    let live_generation = PROTOCOL_GENERATIONS[PROTOCOL_GENERATIONS.len() - 1];
    let retired = retired_generations
        .iter()
        .map(|generation| pipe_name_for_generation(root(), SESSION, Some("agent-a"), generation))
        .collect::<Vec<_>>();
    let live = pipe_name_for_generation(root(), SESSION, Some("agent-a"), live_generation);
    let agentless = retired_generations
        .iter()
        .map(|generation| pipe_name_for_generation(root(), SESSION, None, generation))
        .collect::<Vec<_>>();
    let bare = |name: &str| {
        name.strip_prefix(r"\\.\pipe\")
            .expect("an endpoint is a pipe name")
            .to_owned()
    };
    let names = retired
        .iter()
        .chain(agentless.iter())
        .chain(std::iter::once(&live))
        .map(|name| bare(name))
        .collect::<Vec<_>>();
    let found = matching_pipes(&retired_session_prefixes(root(), SESSION), names);
    let mut expected = retired;
    expected.sort();

    assert_eq!(found, expected);
}
