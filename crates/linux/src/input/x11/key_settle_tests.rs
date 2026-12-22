use std::time::{Duration, Instant};

use super::{KeyClock, KeyEvent, SETTLE, next};

const STEP_MS: [u64; 5] = [0, 1, 150, 200, 450];
const CLIENTS: [usize; 3] = [0, 1, 2];

fn ms(base: Instant, ms: u64) -> Instant {
    base + Duration::from_millis(ms)
}

fn clocks(base: Instant) -> Vec<KeyClock> {
    let mut all = Vec::new();
    for announced_clients in CLIENTS {
        all.push(KeyClock {
            announced_clients,
            last_key: None,
        });
        for step in STEP_MS {
            all.push(KeyClock {
                announced_clients,
                last_key: Some(ms(base, step)),
            });
        }
    }
    all
}

fn events(base: Instant) -> Vec<KeyEvent> {
    let mut all = vec![KeyEvent::Announced];
    for step in STEP_MS {
        all.push(KeyEvent::KeySent(ms(base, step)));
        all.push(KeyEvent::Released(ms(base, step)));
    }
    all
}

#[test]
fn only_the_last_client_leaving_ever_waits() {
    let base = Instant::now();
    for state in clocks(base) {
        for event in events(base) {
            if !matches!(event, KeyEvent::Released(_)) {
                assert_eq!(next(state, event).0, Duration::ZERO, "{state:?} {event:?}");
            }
        }
    }
}

#[test]
fn a_release_waits_at_most_the_settle() {
    let base = Instant::now();
    for state in clocks(base) {
        for event in events(base) {
            assert!(next(state, event).0 <= SETTLE, "{state:?} {event:?}");
        }
    }
}

#[test]
fn a_release_waits_only_for_the_last_client_of_a_process_that_sent_a_key() {
    let base = Instant::now();
    for state in clocks(base) {
        let release = KeyEvent::Released(base);
        let waits = !next(state, release).0.is_zero();
        assert_eq!(
            waits,
            state.announced_clients == 1 && state.last_key.is_some(),
            "{state:?}"
        );
    }
}

#[test]
fn a_client_leaving_before_the_last_one_waits_for_nothing_and_keeps_the_key() {
    let base = Instant::now();
    let sent = ms(base, 10);
    let state = KeyClock {
        announced_clients: 2,
        last_key: Some(sent),
    };
    let (wait, after) = next(state, KeyEvent::Released(ms(base, 50)));
    assert_eq!(wait, Duration::ZERO);
    assert_eq!(
        after,
        KeyClock {
            announced_clients: 1,
            last_key: Some(sent),
        }
    );
}

#[test]
fn the_last_client_settles_once_and_leaves_a_clean_clock() {
    let base = Instant::now();
    let release = KeyEvent::Released(base);
    for state in clocks(base) {
        if state.announced_clients == 0 {
            assert_eq!(next(state, release), (Duration::ZERO, state), "{state:?}");
            continue;
        }
        let (_, after) = next(state, release);
        if after.announced_clients == 0 {
            assert_eq!(after, KeyClock::default(), "{state:?}");
            assert_eq!(next(after, release).0, Duration::ZERO, "{state:?}");
        }
    }
}

#[test]
fn the_wait_is_what_remains_of_the_settle_since_the_last_key() {
    let sent = Instant::now();
    let state = KeyClock {
        announced_clients: 1,
        last_key: Some(sent),
    };
    let wait = |step| next(state, KeyEvent::Released(ms(sent, step))).0;
    assert_eq!(wait(0), SETTLE);
    assert_eq!(wait(150), SETTLE - Duration::from_millis(150));
    assert_eq!(wait(200), Duration::ZERO);
    assert_eq!(wait(450), Duration::ZERO);
}

#[test]
fn a_batch_of_keys_pays_one_settle_for_the_last_key_only() {
    let base = Instant::now();
    let (_, mut state) = next(KeyClock::default(), KeyEvent::Announced);
    let mut paid = Duration::ZERO;
    for key in 0..20u64 {
        let (wait, after) = next(state, KeyEvent::KeySent(ms(base, key)));
        paid += wait;
        state = after;
    }
    let (wait, _) = next(state, KeyEvent::Released(ms(base, 20)));
    assert_eq!(paid, Duration::ZERO);
    assert_eq!(wait, SETTLE - Duration::from_millis(1));
}

#[test]
fn a_client_leaving_keeps_the_settle_the_remaining_client_still_owes() {
    let base = Instant::now();
    let (_, first) = next(KeyClock::default(), KeyEvent::Announced);
    let (_, both) = next(first, KeyEvent::Announced);
    assert_eq!(both.announced_clients, 2);

    let (wait, remaining) = next(both, KeyEvent::Released(ms(base, 0)));
    assert_eq!(wait, Duration::ZERO);
    assert_eq!(remaining.announced_clients, 1);

    let (_, keyed) = next(remaining, KeyEvent::KeySent(ms(base, 10)));
    assert!(keyed.last_key.is_some());

    let (wait, done) = next(keyed, KeyEvent::Released(ms(base, 50)));
    assert_eq!(wait, SETTLE - Duration::from_millis(40));
    assert_eq!(done, KeyClock::default());
}
