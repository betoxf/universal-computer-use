use super::*;
use crate::{AdapterError, SignalFilter, adapter::NoopAdapter};
use serde_json::json;
use std::cell::Cell;

fn scheduler(deadline: Deadline) -> WaitScheduler {
    WaitScheduler::new(&NoopAdapter, &SignalFilter::default(), deadline)
}

#[test]
fn a_ready_step_returns_its_value_without_another_poll() {
    let deadline = Deadline::after(1_000).unwrap();
    let mut scheduler = scheduler(deadline);
    let polls = Cell::new(0);

    let value = poll_until(
        deadline,
        &mut scheduler,
        || {
            polls.set(polls.get() + 1);
            PollOutcome::Ready(7u32)
        },
        |_| panic!("a ready step must not time out"),
    )
    .expect("a ready step succeeds");

    assert_eq!(value, 7);
    assert_eq!(polls.get(), 1);
}

#[test]
fn a_retry_without_evidence_reports_a_timeout_with_no_last_error() {
    let _clock = crate::wait::deadline::VirtualClock::freeze();
    let deadline = Deadline::after(250).unwrap();
    let mut scheduler = scheduler(deadline);
    let polls = Cell::new(0);

    let reported = poll_until(
        deadline,
        &mut scheduler,
        || {
            polls.set(polls.get() + 1);
            PollOutcome::Retry(None)
        },
        Ok,
    )
    .expect("the loop reports its own timeout");

    assert_eq!(reported, None);
    assert!(
        polls.get() > 1,
        "the loop must poll again before timing out"
    );
}

#[test]
fn a_timeout_keeps_the_latest_retry_evidence_past_later_silent_retries() {
    let _clock = crate::wait::deadline::VirtualClock::freeze();
    let deadline = Deadline::after(250).unwrap();
    let mut scheduler = scheduler(deadline);
    let polls = Cell::new(0);

    let reported = poll_until(
        deadline,
        &mut scheduler,
        || {
            let poll = polls.get() + 1;
            polls.set(poll);
            let code = match poll {
                1 => "FIRST",
                2 => "LATEST",
                _ => return PollOutcome::Retry(None),
            };
            PollOutcome::Retry(Some(json!({ "code": code })))
        },
        Ok,
    )
    .expect("the loop reports its own timeout");

    assert_eq!(reported, Some(json!({ "code": "LATEST" })));
    assert!(
        polls.get() > 2,
        "the loop must keep polling until the deadline"
    );
}

#[test]
fn an_adapter_timeout_ends_the_wait_before_the_next_poll() {
    let deadline = Deadline::after(1_000).unwrap();
    let mut scheduler = scheduler(deadline);
    let polls = Cell::new(0);

    let reported = poll_until(
        deadline,
        &mut scheduler,
        || {
            polls.set(polls.get() + 1);
            PollOutcome::Timeout
        },
        Ok,
    )
    .expect("an adapter timeout is still a wait timeout");

    assert_eq!(reported, None);
    assert_eq!(polls.get(), 1);
}

#[test]
fn a_fatal_step_returns_its_own_error_instead_of_a_timeout() {
    let deadline = Deadline::after(1_000).unwrap();
    let mut scheduler = scheduler(deadline);

    let error = poll_until(
        deadline,
        &mut scheduler,
        || PollOutcome::<u32>::Fatal(AdapterError::permission_denied().into()),
        |_| panic!("a fatal step must not be reported as a timeout"),
    )
    .expect_err("a fatal step fails the wait");

    assert_eq!(error.code(), "PERM_DENIED");
}

#[test]
fn a_loop_checked_before_its_first_step_reports_timeout_with_the_seeded_error() {
    let _clock = crate::wait::deadline::VirtualClock::freeze();
    let deadline = Deadline::after(0).unwrap();
    let polls = Cell::new(0);

    let reported = PollLoop::clock(deadline)
        .checked_before_step()
        .seeded_with(Some(json!({ "code": "SEEDED" })))
        .run::<u32>(
            || {
                polls.set(polls.get() + 1);
                PollOutcome::Ready(1)
            },
            |last_error| Ok(u32::from(last_error.is_some())),
        )
        .expect("an expired deadline ends the loop");

    assert_eq!(reported, 1);
    assert_eq!(polls.get(), 0);
}

#[test]
fn a_loop_that_probes_first_reads_once_under_an_expired_deadline() {
    let _clock = crate::wait::deadline::VirtualClock::freeze();
    let deadline = Deadline::after(0).unwrap();
    let polls = Cell::new(0);

    let value = PollLoop::clock(deadline)
        .probe_first()
        .run(
            || {
                polls.set(polls.get() + 1);
                PollOutcome::Ready(7u32)
            },
            |_| panic!("a first read that settles must not time out"),
        )
        .expect("the first read settles the wait");

    assert_eq!(value, 7);
    assert_eq!(polls.get(), 1);
}

#[test]
fn a_loop_that_probes_first_reads_again_only_while_time_remains() {
    let _clock = crate::wait::deadline::VirtualClock::freeze();
    let deadline = Deadline::after(150).unwrap();
    let polls = Cell::new(0);

    let reported = PollLoop::clock(deadline)
        .probe_first()
        .run::<u32>(
            || {
                polls.set(polls.get() + 1);
                PollOutcome::Retry(None)
            },
            |_| Ok(0),
        )
        .expect("the loop reports its own timeout");

    assert_eq!(reported, 0);
    assert_eq!(
        polls.get(),
        2,
        "a pause the deadline ended must not start another read"
    );
}
