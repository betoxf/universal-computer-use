use super::{InvokeEvent, InvokePhase, advance};

const PHASES: [InvokePhase; 4] = [
    InvokePhase::Dispatched,
    InvokePhase::Completed,
    InvokePhase::ModalOpen,
    InvokePhase::Uncertain,
];
const EVENTS: [InvokeEvent; 4] = [
    InvokeEvent::Returned,
    InvokeEvent::WindowAppeared,
    InvokeEvent::DeadlineExpired,
    InvokeEvent::Tick,
];

#[test]
fn a_terminal_phase_absorbs_every_event() {
    for phase in PHASES.into_iter().filter(|phase| phase.is_terminal()) {
        for event in EVENTS {
            assert_eq!(advance(phase, event), phase, "{phase:?} on {event:?}");
        }
    }
}

#[test]
fn the_transition_table_is_exactly_the_documented_one() {
    let expected = [
        (InvokeEvent::Returned, InvokePhase::Completed),
        (InvokeEvent::WindowAppeared, InvokePhase::ModalOpen),
        (InvokeEvent::DeadlineExpired, InvokePhase::Uncertain),
        (InvokeEvent::Tick, InvokePhase::Dispatched),
    ];
    for (event, phase) in expected {
        assert_eq!(advance(InvokePhase::Dispatched, event), phase, "{event:?}");
    }
}

fn run(events: &[InvokeEvent]) -> InvokePhase {
    events.iter().fold(InvokePhase::Dispatched, |phase, event| {
        advance(phase, *event)
    })
}

#[test]
fn every_event_sequence_to_depth_five_reaches_a_stable_phase_and_a_deadline_always_ends_the_wait() {
    let mut sequences: Vec<Vec<InvokeEvent>> = vec![Vec::new()];
    for _ in 0..5 {
        let mut next = Vec::new();
        for sequence in &sequences {
            for event in EVENTS {
                let mut extended = sequence.clone();
                extended.push(event);
                next.push(extended);
            }
        }
        for sequence in &next {
            let phase = run(sequence);
            let first_decisive = sequence
                .iter()
                .find(|event| **event != InvokeEvent::Tick)
                .copied();
            let expected = match first_decisive {
                None => InvokePhase::Dispatched,
                Some(InvokeEvent::Returned) => InvokePhase::Completed,
                Some(InvokeEvent::WindowAppeared) => InvokePhase::ModalOpen,
                Some(_) => InvokePhase::Uncertain,
            };
            assert_eq!(phase, expected, "{sequence:?}");
            if sequence.contains(&InvokeEvent::DeadlineExpired) {
                assert!(phase.is_terminal(), "{sequence:?} must end the wait");
            }
        }
        sequences = next;
    }
}
