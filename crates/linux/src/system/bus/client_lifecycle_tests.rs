use super::{ClientAction, ClientEvent, ClientState, next};

const STATES: [ClientState; 2] = [ClientState::Closed, ClientState::Listening];
const EVENTS: [ClientEvent; 3] = [
    ClientEvent::Read,
    ClientEvent::Probe,
    ClientEvent::RegistryReplaced,
];
const DEPTH: usize = 8;

fn sequences(depth: usize) -> Vec<Vec<ClientEvent>> {
    let mut all = vec![Vec::new()];
    let mut layer = vec![Vec::new()];
    for _ in 0..depth {
        layer = layer
            .iter()
            .flat_map(|prefix| {
                EVENTS.iter().map(move |event| {
                    let mut longer = prefix.clone();
                    longer.push(*event);
                    longer
                })
            })
            .collect();
        all.extend(layer.iter().cloned());
    }
    all
}

fn announcements(start: ClientState, events: &[ClientEvent]) -> (usize, ClientState) {
    events.iter().fold((0, start), |(count, state), event| {
        let (action, after) = next(state, *event);
        (count + usize::from(action.announces()), after)
    })
}

#[test]
fn every_state_and_event_pair_has_the_stated_action() {
    use ClientAction::{Announce, None as Nothing, OpenAnnounced, OpenSilent};
    use ClientEvent::{Probe, Read, RegistryReplaced};
    use ClientState::{Closed, Listening};
    let table = [
        (Closed, Read, OpenAnnounced, Listening),
        (Closed, Probe, OpenSilent, Closed),
        (Closed, RegistryReplaced, Nothing, Closed),
        (Listening, Read, Nothing, Listening),
        (Listening, Probe, Nothing, Listening),
        (Listening, RegistryReplaced, Announce, Listening),
    ];
    assert_eq!(table.len(), STATES.len() * EVENTS.len());
    for (state, event, action, after) in table {
        assert_eq!(next(state, event), (action, after), "{state:?} {event:?}");
    }
}

#[test]
fn a_process_that_only_probes_never_announces() {
    let quiet = [ClientEvent::Probe, ClientEvent::RegistryReplaced];
    for events in sequences(DEPTH) {
        if events.iter().all(|event| quiet.contains(event)) {
            let (count, state) = announcements(ClientState::Closed, &events);
            assert_eq!((count, state), (0, ClientState::Closed), "{events:?}");
        }
    }
}

#[test]
fn an_announcement_follows_only_a_read_or_a_replaced_registry() {
    for events in sequences(DEPTH) {
        let mut state = ClientState::Closed;
        for event in &events {
            let (action, after) = next(state, *event);
            if action.announces() {
                assert!(
                    matches!(event, ClientEvent::Read | ClientEvent::RegistryReplaced),
                    "{events:?}"
                );
            }
            state = after;
        }
    }
}

#[test]
fn a_probe_never_makes_the_client_listening() {
    for state in STATES {
        assert_eq!(next(state, ClientEvent::Probe).1, state);
    }
}
