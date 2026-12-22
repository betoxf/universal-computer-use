use std::sync::Arc;
use std::time::{Duration, Instant};

use super::child_tests::run;
use super::tests::{Desk, front};
use super::*;

#[derive(Clone, Copy, Debug)]
enum Appears {
    Never,
    Quiet(u64),
    Focused(u64),
}

#[derive(Clone, Copy, Debug)]
enum Front {
    Stays,
    ForeignTakesIt(u64),
}

#[derive(Clone, Copy, Debug)]
enum Ends {
    Pending,
    Quiet,
    GivenBack,
}

struct Case {
    wait: HelperWait,
    appears: Appears,
    exits_at: Option<u64>,
    front: Front,
    ends: Ends,
    waits_ms: (u64, u64),
}

const PENDING: Option<&str> = Some("child_window_pending");

use Appears::{Focused, Never, Quiet};
use HelperWait::{AfterAction as Act, AfterLaunch as Launch};

const fn case(wait: HelperWait, appears: Appears, ends: Ends, waits_ms: (u64, u64)) -> Case {
    Case {
        wait,
        appears,
        exits_at: None,
        front: Front::Stays,
        ends,
        waits_ms,
    }
}

const fn exiting(mut case: Case, at: u64) -> Case {
    case.exits_at = Some(at);
    case
}

const fn foreign(mut case: Case, at: u64) -> Case {
    case.front = Front::ForeignTakesIt(at);
    case
}

const CASES: &[Case] = &[
    case(Act, Never, Ends::Pending, (450, 900)),
    exiting(case(Act, Never, Ends::Quiet, (100, 450)), 150),
    case(Act, Quiet(150), Ends::Quiet, (350, 900)),
    case(Act, Focused(150), Ends::GivenBack, (350, 900)),
    exiting(case(Act, Focused(150), Ends::Quiet, (50, 450)), 100),
    case(Act, Quiet(1_100), Ends::Pending, (450, 900)),
    case(Act, Focused(1_100), Ends::Pending, (450, 900)),
    foreign(case(Act, Never, Ends::Pending, (450, 900)), 100),
    foreign(case(Act, Focused(150), Ends::GivenBack, (100, 900)), 100),
    case(Launch, Focused(1_100), Ends::GivenBack, (1_000, 2_500)),
    exiting(case(Launch, Never, Ends::Quiet, (100, 450)), 150),
];

type Event = Box<dyn FnOnce(&Desk) + Send>;

fn schedule(desk: &Arc<Desk>, mut events: Vec<(u64, Event)>) {
    if events.is_empty() {
        return;
    }
    events.sort_by_key(|(ms, _)| *ms);
    let desk = Arc::clone(desk);
    std::thread::spawn(move || {
        let start = Instant::now();
        for (ms, change) in events {
            let target = Duration::from_millis(ms);
            if let Some(remaining) = target.checked_sub(start.elapsed()) {
                std::thread::sleep(remaining);
            }
            change(&desk);
        }
    });
}

#[test]
fn every_helper_watch_case_ends_as_the_table_says() {
    for case in CASES {
        let desk = Arc::new(Desk::new(true));
        let (_, pending, lease) = run(&desk, case.wait, 5_000);
        drop(lease);
        let mut events: Vec<(u64, Event)> = Vec::new();
        match case.appears {
            Appears::Never => {}
            Appears::Quiet(ms) => events.push((
                ms,
                Box::new(|desk| {
                    let mut view = front("user", &["user", "child"]);
                    view.owners = vec![1, 300];
                    *desk.now.lock().unwrap() = view;
                }),
            )),
            Appears::Focused(ms) => events.push((
                ms,
                Box::new(|desk| {
                    *desk.now.lock().unwrap() = front("child", &["user", "child"]);
                }),
            )),
        }
        if let Front::ForeignTakesIt(ms) = case.front {
            events.push((ms, Box::new(Desk::other_takes_front)));
        }
        if let Some(ms) = case.exits_at {
            events.push((ms, Box::new(|desk| desk.kids.lock().unwrap().clear())));
        }
        schedule(&desk, events);
        let started = Instant::now();
        let resolution = pending.unwrap().finish(&*desk);
        let waited = started.elapsed().as_millis() as u64;
        let label = (case.wait, case.appears, case.exits_at, case.front);
        let (outcome, reason, given_back) = match case.ends {
            Ends::Pending => (FrontOutcome::Clean, PENDING, false),
            Ends::Quiet => (FrontOutcome::Clean, None, false),
            Ends::GivenBack => (FrontOutcome::GivenBack, None, true),
        };
        assert_eq!(resolution.outcome, outcome, "{label:?}");
        assert_eq!(resolution.pending_reason, reason, "{label:?}");
        assert_eq!(desk.gave_back_at().is_some(), given_back, "{label:?}");
        assert!(
            (case.waits_ms.0..=case.waits_ms.1).contains(&waited),
            "{label:?} waited {waited} ms"
        );
    }
}
