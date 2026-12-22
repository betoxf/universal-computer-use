use super::{HeldKeys, KeySink};
use agent_desktop_core::AdapterError;
use std::cell::RefCell;
use std::rc::Rc;

type Key = usize;
type Attempt = (Key, bool, bool);

#[derive(Clone, Default)]
struct Log {
    attempts: Rc<RefCell<Vec<Attempt>>>,
    settles: Rc<RefCell<usize>>,
}

struct RecordingSink {
    log: Log,
    fail_on: Option<(Key, bool)>,
}

impl KeySink for RecordingSink {
    type Event = (Key, bool);

    fn post(&mut self, event: &Self::Event) -> Result<(), AdapterError> {
        let failing = self.fail_on == Some(*event);
        self.log
            .attempts
            .borrow_mut()
            .push((event.0, event.1, !failing));
        if failing {
            Err(AdapterError::internal("injected post failure"))
        } else {
            Ok(())
        }
    }

    fn settle(&mut self) {
        *self.log.settles.borrow_mut() += 1;
    }
}

#[derive(Clone, Copy, Debug)]
enum Exit {
    Complete,
    ExplicitRelease,
    AbortAfter(usize),
}

fn run(keys: usize, fail_on: Option<(Key, bool)>, exit: Exit) -> Log {
    let log = Log::default();
    let sink = RecordingSink {
        log: log.clone(),
        fail_on,
    };
    let mut held = HeldKeys::new(sink);
    let limit = match exit {
        Exit::AbortAfter(count) => count.min(keys),
        _ => keys,
    };
    for key in 0..limit {
        if held.press(&(key, true), (key, false)).is_err() {
            break;
        }
    }
    if matches!(exit, Exit::ExplicitRelease | Exit::Complete) {
        let _ = held.release_all();
        let _ = held.release_all();
    }
    drop(held);
    log
}

fn assert_no_key_left_down(log: &Log, context: &str) {
    let attempts = log.attempts.borrow();
    let downs: Vec<Key> = attempts
        .iter()
        .filter(|(_, down, ok)| *down && *ok)
        .map(|(key, _, _)| *key)
        .collect();
    let ups: Vec<Key> = attempts
        .iter()
        .filter(|(_, down, _)| !*down)
        .map(|(key, _, _)| *key)
        .collect();
    let mut expected = downs.clone();
    expected.reverse();
    assert_eq!(
        ups, expected,
        "ups must mirror the posted downs in reverse: {context}"
    );
    let last_down = attempts.iter().rposition(|(_, down, _)| *down);
    let first_up = attempts.iter().position(|(_, down, _)| !*down);
    if let (Some(down), Some(up)) = (last_down, first_up) {
        assert!(down < up, "no up before the last down: {context}");
    }
    let settles = *log.settles.borrow();
    assert_eq!(
        settles,
        ups.len().saturating_sub(1),
        "4 ms settle between ups only: {context}"
    );
}

#[test]
fn no_key_stays_down_after_any_press_sequence_and_failure() {
    let mut scenarios = 0;
    for keys in 0..=4 {
        let mut failures: Vec<Option<(Key, bool)>> = vec![None];
        for key in 0..keys {
            failures.push(Some((key, true)));
            failures.push(Some((key, false)));
        }
        let mut exits = vec![Exit::Complete, Exit::ExplicitRelease];
        exits.extend((0..=keys).map(Exit::AbortAfter));
        for fail_on in &failures {
            for exit in &exits {
                let log = run(keys, *fail_on, *exit);
                assert_no_key_left_down(&log, &format!("keys={keys} fail={fail_on:?} {exit:?}"));
                scenarios += 1;
            }
        }
    }
    assert!(
        scenarios > 100,
        "scenario space was enumerated: {scenarios}"
    );
}
