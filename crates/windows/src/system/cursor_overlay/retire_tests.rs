use super::retirement_targets;
use crate::system::cursor_overlay::pipe_name::{
    PROTOCOL_GENERATIONS, pipe_name, pipe_name_for_generation,
};
use std::path::Path;

/// Deliberately not shaped like a home directory: the privacy scan reads
/// `C:\Users\<name>` as an operator identity wherever it appears, and a pipe
/// name hashes whatever root it is handed, so a fixture only has to be a path.
fn root() -> &'static Path {
    Path::new(r"C:\ProgramData\agent-desktop-fixture")
}

const SESSION: &str = "s0000001";

/// The shipped ledger pins what the sweep clears: every generation before the live
/// one, and never the live one.
#[test]
fn the_shipped_ledger_targets_every_earlier_generation_and_not_the_live_one() {
    let targets = retirement_targets(root(), SESSION, None, &PROTOCOL_GENERATIONS, &[]);
    let earlier = &PROTOCOL_GENERATIONS[..PROTOCOL_GENERATIONS.len() - 1];

    assert_eq!(
        targets,
        earlier
            .iter()
            .map(|generation| pipe_name_for_generation(root(), SESSION, None, generation))
            .collect::<Vec<_>>()
    );
    assert!(targets.contains(&pipe_name_for_generation(root(), SESSION, None, "w2")));
    assert!(!targets.contains(&pipe_name(root(), SESSION, None)));
}

/// An agent's upgrade must clear that agent's pipe of every retired generation.
/// The renderer behind it draws on its own, so a sweep that only cleared the
/// agent-less pipes would leave a `w1` cursor on screen for the session's life.
#[test]
fn an_agent_upgrade_targets_that_agents_pipe_of_every_retired_generation() {
    let targets = retirement_targets(root(), SESSION, Some("agent-a"), &PROTOCOL_GENERATIONS, &[]);
    let earlier = &PROTOCOL_GENERATIONS[..PROTOCOL_GENERATIONS.len() - 1];
    let mut expected = Vec::new();
    for generation in earlier {
        expected.push(pipe_name_for_generation(
            root(),
            SESSION,
            Some("agent-a"),
            generation,
        ));
        expected.push(pipe_name_for_generation(root(), SESSION, None, generation));
    }

    assert_eq!(targets, expected);
    for generation in earlier {
        assert!(
            !targets.contains(&pipe_name_for_generation(
                root(),
                SESSION,
                Some("agent-b"),
                generation
            )),
            "another agent's renderer is not this agent's to retire"
        );
    }
    assert!(
        !targets.contains(&pipe_name(root(), SESSION, Some("agent-a"))),
        "the live generation must never be a retirement target"
    );
}

/// What a bump must produce: the displaced generation's name becomes a target,
/// and the name this build is about to serve on never does. A sweep that
/// included the live name would send a `Disable` to the renderer it is about
/// to start, or end that renderer's process outright.
#[test]
fn a_bumped_ledger_targets_the_displaced_generation_and_never_the_live_one() {
    let targets = retirement_targets(root(), SESSION, None, &["w1", "w2"], &[]);

    assert_eq!(
        targets,
        vec![pipe_name_for_generation(root(), SESSION, None, "w1")],
        "the generation the append displaced is the one to clear"
    );
    assert!(
        !targets.contains(&pipe_name_for_generation(root(), SESSION, None, "w2")),
        "the live generation must never be a retirement target"
    );
}

/// A target names this session and no other. The sweep runs on every enable,
/// so a target derived from another session would reach into that session's
/// renderer and disable it — or end its process.
///
/// The ledger here names generations the shipped one does not, so that the
/// live name is genuinely a different name and the assertion below is a real
/// question rather than a comparison of a value with itself.
#[test]
fn a_target_is_scoped_to_the_session_being_enabled() {
    let targets = retirement_targets(root(), SESSION, None, &["x1", "x2"], &[]);

    assert_eq!(
        targets,
        vec![pipe_name_for_generation(root(), SESSION, None, "x1")]
    );
    assert!(
        !targets.contains(&pipe_name_for_generation(root(), "s0000002", None, "x1")),
        "another session's renderer is not this session's to retire"
    );
    assert!(
        !targets.contains(&pipe_name(root(), SESSION, None)),
        "and neither is the name this build is about to serve on"
    );
}

#[test]
fn a_session_sweep_covers_discovered_retired_per_agent_pipes() {
    let discovered = vec![
        pipe_name_for_generation(root(), SESSION, Some("agent-a"), "w1"),
        pipe_name_for_generation(root(), SESSION, Some("agent-b"), "w1"),
    ];

    let targets = retirement_targets(root(), SESSION, None, &PROTOCOL_GENERATIONS, &discovered);

    for name in &discovered {
        assert!(targets.contains(name), "{name} missing from {targets:?}");
    }
}

#[test]
fn an_agent_scoped_sweep_ignores_discovered_other_agent_pipes() {
    let discovered = vec![pipe_name_for_generation(
        root(),
        SESSION,
        Some("agent-b"),
        "w1",
    )];

    let targets = retirement_targets(
        root(),
        SESSION,
        Some("agent-a"),
        &PROTOCOL_GENERATIONS,
        &discovered,
    );

    assert!(!targets.contains(&discovered[0]), "{targets:?}");
}
