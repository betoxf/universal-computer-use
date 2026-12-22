use std::sync::Arc;
use std::time::{Duration, Instant};

use agent_desktop_core::{DeliverySemantics, ErrorCode};

use crate::input::keyboard::keymap_edit::KeymapEdit;
use crate::input::plan::Plan;
use crate::input::step::Step;
use crate::input::x11::seam_log_tests::{Logged, Recorded, deadline, drag_plan, roomy, tap_plan};
use crate::input::x11::wire_hooks_tests::{fail_at, panic_at, stall_at};
use crate::input::x11::worker_slot::WorkerSlot;

const REMAPPED: [u32; 2] = [0x1234, 0x1234];

fn remap_plan() -> Plan {
    let mut plan = tap_plan(12);
    plan.steps.insert(
        0,
        Step::Keymap(KeymapEdit {
            keycode: 12,
            keysyms: REMAPPED.to_vec(),
        }),
    );
    plan
}

fn stalled_gesture() -> Plan {
    let button = |down| Step::Button { code: 1, down };
    Plan {
        steps: vec![
            button(true),
            Step::MoveTo { x: 40, y: 40 },
            Step::MoveTo { x: 50, y: 50 },
            button(false),
        ],
        release_origin: Some((5, 5)),
        receiver: None,
    }
}

fn presses_and_releases(logged: &Logged) -> Vec<Recorded> {
    logged
        .events()
        .into_iter()
        .filter(|event| !matches!(event, Recorded::Move(..)))
        .collect()
}

#[test]
fn a_clean_gesture_delivers_every_step_and_reports_the_count() {
    let logged = Logged::start();

    let delivery = logged
        .run(vec![drag_plan()], &mut || Ok(()), roomy(), None, None)
        .expect("delivered");

    assert_eq!(delivery.delivered_events, 5);
    assert_eq!(
        presses_and_releases(&logged),
        [Recorded::Button(1, true), Recorded::Button(1, false)]
    );
    assert_eq!(logged.events().last(), Some(&Recorded::Button(1, false)));
}

#[test]
fn a_sink_failing_on_the_fourth_event_ends_with_a_release_at_the_origin() {
    let logged = Logged::start();

    let error = logged
        .run(
            vec![drag_plan()],
            &mut || Ok(()),
            roomy(),
            None,
            Some(fail_at(4)),
        )
        .expect_err("aborted");

    let recorded = logged.events();
    assert_eq!(
        recorded[recorded.len() - 2..],
        [Recorded::Move(10, 10), Recorded::Button(1, false)]
    );
    let details = error.details.expect("evidence");
    assert_eq!(details["delivered_events"], 3);
    assert_eq!(details["emergency_release_posted"], true);
    assert_eq!(details["emergency_release_acknowledged"], true);
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
}

#[test]
fn a_deadline_inside_a_dwell_releases_and_reports_a_timeout_with_evidence() {
    let logged = Logged::start();
    let mut dwell = drag_plan();
    dwell.steps.insert(2, Step::Pause(Duration::from_secs(10)));

    let error = logged
        .run(vec![dwell], &mut || Ok(()), deadline(150), None, None)
        .expect_err("timed out");

    assert_eq!(error.code, ErrorCode::Timeout);
    let details = error.details.expect("evidence");
    assert_eq!(details["delivered_events"], 2);
    assert_eq!(details["physical_delivery_started"], true);
    logged.wait_for(|events| events.last() == Some(&Recorded::Button(1, false)));
    assert!(!logged.button_is_down(1));
}

#[test]
fn a_caller_whose_deadline_passed_gets_the_timeout_and_the_worker_still_releases() {
    let logged = Logged::start();
    let started = Instant::now();

    let error = logged
        .run(
            vec![stalled_gesture()],
            &mut || Ok(()),
            deadline(100),
            None,
            Some(stall_at(2, Duration::from_millis(900))),
        )
        .expect_err("timed out");

    assert!(started.elapsed() < Duration::from_millis(800));
    assert_eq!(error.code, ErrorCode::Timeout);
    assert_eq!(error.details.expect("evidence")["delivered_events"], 1);
    logged.wait_for(|events| events.contains(&Recorded::Button(1, false)));
    assert!(!logged.events().contains(&Recorded::Move(50, 50)));
}

#[test]
fn a_worker_that_panics_after_a_press_still_releases() {
    let slot = Arc::new(WorkerSlot::default());
    let logged = Logged::start();

    let error = logged
        .run(
            vec![stalled_gesture()],
            &mut || Ok(()),
            roomy(),
            Some(Arc::clone(&slot)),
            Some(panic_at(2)),
        )
        .expect_err("worker lost");

    logged.wait_for(|events| events.last() == Some(&Recorded::Button(1, false)));
    assert_eq!(error.details.expect("evidence")["delivered_events"], 1);
    logged
        .run(
            vec![tap_plan(39)],
            &mut || Ok(()),
            roomy(),
            Some(slot),
            None,
        )
        .expect("the panicking worker released its slot");
}

#[test]
fn a_remap_is_restored_after_success() {
    let logged = Logged::start();
    let original = logged.keysyms_of(12);

    logged
        .run(vec![remap_plan()], &mut || Ok(()), roomy(), None, None)
        .expect("typed");

    assert_eq!(logged.keysyms_of(12), original);
    assert_eq!(
        logged
            .events()
            .iter()
            .filter(|event| **event == Recorded::Remapped)
            .count(),
        2
    );
}

#[test]
fn a_remap_is_restored_after_a_failure_between_the_remap_and_the_press() {
    let logged = Logged::start();
    let original = logged.keysyms_of(12);

    let error = logged
        .run(
            vec![remap_plan()],
            &mut || Ok(()),
            roomy(),
            None,
            Some(fail_at(2)),
        )
        .expect_err("failed");

    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(logged.keysyms_of(12), original);
}

#[test]
fn a_remap_is_restored_after_the_deadline_cancels_the_call() {
    let logged = Logged::start();
    let original = logged.keysyms_of(12);
    let slow = Plan {
        steps: vec![
            remap_plan().steps.remove(0),
            Step::Pause(Duration::from_secs(10)),
        ],
        release_origin: None,
        receiver: None,
    };
    let slot = Arc::new(WorkerSlot::default());

    let error = logged
        .run(
            vec![slow],
            &mut || Ok(()),
            deadline(200),
            Some(Arc::clone(&slot)),
            None,
        )
        .expect_err("the deadline cancels the call");
    let _finished = slot
        .claim(roomy())
        .expect("the worker finishes restoring before the slot frees");

    assert_eq!(error.code, ErrorCode::Timeout);
    let edits = logged
        .events()
        .into_iter()
        .filter(|event| *event == Recorded::Remapped)
        .count();
    assert_eq!(edits, 2);
    assert_eq!(logged.keysyms_of(12), original);
}

#[test]
fn a_failure_in_a_later_plan_is_delivered_unverified_with_the_whole_count() {
    let logged = Logged::start();

    let error = logged
        .run(
            vec![tap_plan(38), tap_plan(39)],
            &mut || Ok(()),
            roomy(),
            None,
            Some(fail_at(3)),
        )
        .expect_err("the second plan fails");

    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    assert_eq!(error.details.expect("evidence")["delivered_events"], 2);
    assert_eq!(
        logged.events(),
        [Recorded::Key(38, true), Recorded::Key(38, false)]
    );
    assert!(!logged.key_is_down(39));
}

#[test]
fn a_first_gate_refusal_is_safe_to_retry_and_sends_nothing() {
    let logged = Logged::start();
    let mut gate = || Err(agent_desktop_core::AdapterError::internal("window lost"));

    let error = logged
        .run(vec![tap_plan(38)], &mut gate, roomy(), None, None)
        .expect_err("the first plan is refused");

    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert!(logged.events().is_empty());
}

#[test]
fn a_gate_that_stops_a_later_plan_is_delivered_unverified() {
    let logged = Logged::start();
    let mut calls = 0;
    let mut gate = || {
        calls += 1;
        if calls == 2 {
            Err(agent_desktop_core::AdapterError::internal("window lost"))
        } else {
            Ok(())
        }
    };

    let error = logged
        .run(
            vec![tap_plan(38), tap_plan(39)],
            &mut gate,
            roomy(),
            None,
            None,
        )
        .expect_err("the gate stops the second plan");

    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    assert_eq!(error.message, "window lost");
    assert_eq!(error.details.expect("evidence")["delivered_events"], 2);
    assert_eq!(
        logged.events(),
        [Recorded::Key(38, true), Recorded::Key(38, false)]
    );
}

#[test]
fn a_call_that_starts_while_a_timed_out_worker_releases_is_refused_and_sends_nothing() {
    let slot = Arc::new(WorkerSlot::default());
    let logged = Logged::start();
    logged
        .run(
            vec![stalled_gesture()],
            &mut || Ok(()),
            deadline(100),
            Some(Arc::clone(&slot)),
            Some(stall_at(2, Duration::from_secs(6))),
        )
        .expect_err("the first call timed out");

    let error = logged
        .run(
            vec![tap_plan(38)],
            &mut || Ok(()),
            deadline(150),
            Some(slot),
            None,
        )
        .expect_err("the worker has not released yet");

    assert_eq!(
        error.details.expect("evidence")["cause"],
        "previous_release_outstanding"
    );
    assert!(!logged.events().contains(&Recorded::Key(38, true)));
}

#[test]
fn a_call_with_time_left_waits_for_the_release_and_then_runs_after_it() {
    let slot = Arc::new(WorkerSlot::default());
    let logged = Logged::start();
    logged
        .run(
            vec![stalled_gesture()],
            &mut || Ok(()),
            deadline(100),
            Some(Arc::clone(&slot)),
            Some(stall_at(2, Duration::from_millis(500))),
        )
        .expect_err("the first call timed out");

    logged
        .run(
            vec![tap_plan(38)],
            &mut || Ok(()),
            roomy(),
            Some(slot),
            None,
        )
        .expect("the second call runs once the first worker is done");

    let recorded = logged.events();
    let release = recorded
        .iter()
        .position(|event| *event == Recorded::Button(1, false))
        .expect("the first worker released");
    let press = recorded
        .iter()
        .position(|event| *event == Recorded::Key(38, true))
        .expect("the second call pressed");
    assert!(release < press);
}
