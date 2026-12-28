use super::{RendererEvent as E, RendererState as S};

const STATES: [S; 5] = [
    S::NotStarted,
    S::Spawned,
    S::PeerVerified,
    S::Drawn,
    S::Failed,
];

const EVENTS: [E; 6] = [
    E::SpawnRefused,
    E::SpawnStarted,
    E::PeerVerified,
    E::PeerRejected,
    E::FrameAcknowledged,
    E::DeadlineElapsed,
];

const HAPPY_PATH: [E; 3] = [E::SpawnStarted, E::PeerVerified, E::FrameAcknowledged];

fn run(events: &[E]) -> S {
    events
        .iter()
        .fold(S::NotStarted, |state, event| state.on(*event))
}

fn every_sequence_up_to(depth: usize, visit: &mut impl FnMut(&[E])) {
    fn extend(prefix: &mut Vec<E>, depth: usize, visit: &mut impl FnMut(&[E])) {
        visit(prefix);
        if prefix.len() == depth {
            return;
        }
        for event in EVENTS {
            prefix.push(event);
            extend(prefix, depth, visit);
            prefix.pop();
        }
    }
    extend(&mut Vec::new(), depth, visit);
}

#[test]
fn the_transition_table_has_exactly_the_advancing_edges() {
    let mut advancing = Vec::new();
    for state in STATES {
        for event in EVENTS {
            let next = state.on(event);
            if next != state && next != S::Failed {
                advancing.push((state, event, next));
            }
        }
    }
    assert_eq!(
        advancing,
        vec![
            (S::NotStarted, E::SpawnStarted, S::Spawned),
            (S::Spawned, E::PeerVerified, S::PeerVerified),
            (S::PeerVerified, E::FrameAcknowledged, S::Drawn),
        ]
    );
}

#[test]
fn every_event_sequence_to_depth_six_is_rendered_only_when_it_starts_with_the_whole_path() {
    let mut visited = 0_usize;
    let mut rendered = 0_usize;
    every_sequence_up_to(6, &mut |events| {
        visited += 1;
        let expected = events.starts_with(&HAPPY_PATH);
        assert_eq!(run(events).is_rendered(), expected, "{events:?}");
        rendered += usize::from(expected);
    });
    assert_eq!(visited, 55_987);
    assert_eq!(rendered, 1 + 6 + 36 + 216);
}
