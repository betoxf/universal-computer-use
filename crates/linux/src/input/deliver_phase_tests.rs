use std::collections::BTreeSet;

use super::*;

const EDGES: [(Phase, Phase); 14] = [
    (Phase::Requested, Phase::Resolved),
    (Phase::Resolved, Phase::Planned),
    (Phase::Planned, Phase::Prepared),
    (Phase::Planned, Phase::Refused),
    (Phase::Prepared, Phase::InFlight),
    (Phase::Prepared, Phase::Finished),
    (Phase::Prepared, Phase::Refused),
    (Phase::InFlight, Phase::Verified),
    (Phase::InFlight, Phase::Unverified),
    (Phase::InFlight, Phase::UnknownOrPartial),
    (Phase::Verified, Phase::Releasing),
    (Phase::Unverified, Phase::Releasing),
    (Phase::UnknownOrPartial, Phase::Releasing),
    (Phase::Releasing, Phase::Finished),
];

fn edges() -> BTreeSet<(Phase, Phase)> {
    EDGES.into_iter().collect()
}

#[test]
fn the_edge_table_is_the_fixed_models_phase_edges_over_every_pair() {
    let edges = edges();
    assert!(
        edges.len() >= 12,
        "the table holds the phase edges: {edges:?}"
    );
    for from in PHASES {
        for to in PHASES {
            assert_eq!(
                advance(from, to),
                edges.contains(&(from, to)),
                "{from:?} -> {to:?}"
            );
        }
    }
}

#[test]
fn a_lifecycle_refuses_a_move_the_table_does_not_have_and_keeps_its_phase() {
    let mut life = Lifecycle::at(Phase::Planned);
    life.step(Phase::Prepared).expect("armed");
    life.step(Phase::InFlight).expect("writing");
    let error = life.step(Phase::Prepared).expect_err("no way back");
    assert!(error.message.contains("InFlight"));
    assert_eq!(life.phase(), Phase::InFlight);
    life.step(Phase::Unverified).expect("read back");
    life.step(Phase::Releasing).expect("releasing");
    life.step(Phase::Finished).expect("done");
    assert!(life.step(Phase::Finished).is_err());
}
