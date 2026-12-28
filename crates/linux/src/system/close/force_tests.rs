use std::time::Duration;

use agent_desktop_core::{AdapterError, DeliverySemantics, ErrorCode, InteractionPolicy};

use super::{Progress, Request, Step, TERM_GRACE, expired, grace_within, next_step};
use super::{record_sent, send_error};
use crate::system::process::liveness::Liveness;
use crate::system::signal::Sent;
use crate::system::signal::Signal;

const SECOND: Duration = Duration::from_secs(1);

fn request() -> Request<'static> {
    Request {
        name: "Calculator",
        pid: 42,
        instance: None,
        force: true,
        policy: InteractionPolicy::headless(),
    }
}

fn termed(at: Duration, remaining: Duration) -> Progress {
    let mut progress = Progress::default();
    record_sent(&mut progress, Signal::Term, Sent::Delivered, at, remaining);
    progress
}

#[test]
fn a_gone_process_gets_no_signal() {
    let progress = Progress::default();
    assert_eq!(
        next_step(&progress, Liveness::Gone, Duration::ZERO),
        Step::Finished
    );
}

#[test]
fn a_live_process_gets_term_first_and_a_stopped_one_kill_alone() {
    let progress = Progress::default();
    assert_eq!(
        next_step(&progress, Liveness::Alive, Duration::ZERO),
        Step::Send(Signal::Term)
    );
    assert_eq!(
        next_step(&progress, Liveness::Stopped, Duration::ZERO),
        Step::Send(Signal::Kill)
    );
}

#[test]
fn kill_follows_term_only_after_the_grace_has_passed() {
    let progress = termed(Duration::ZERO, Duration::from_secs(10));
    assert_eq!(
        next_step(
            &progress,
            Liveness::Alive,
            TERM_GRACE - Duration::from_millis(1)
        ),
        Step::Wait
    );
    assert_eq!(
        next_step(&progress, Liveness::Alive, TERM_GRACE),
        Step::Send(Signal::Kill)
    );
}

#[test]
fn kill_is_sent_once_while_the_process_takes_time_to_leave() {
    let mut progress = termed(Duration::ZERO, Duration::from_secs(10));
    record_sent(
        &mut progress,
        Signal::Kill,
        Sent::Delivered,
        TERM_GRACE,
        SECOND,
    );
    for liveness in [Liveness::Alive, Liveness::Stopped] {
        assert_eq!(next_step(&progress, liveness, TERM_GRACE * 5), Step::Wait);
    }
}

#[test]
fn the_grace_is_cut_to_half_of_a_short_budget() {
    assert_eq!(
        grace_within(Duration::from_millis(1_000)),
        Duration::from_millis(500)
    );
    assert_eq!(grace_within(Duration::from_secs(60)), TERM_GRACE);
    let progress = termed(Duration::ZERO, Duration::from_millis(1_000));
    assert_eq!(
        next_step(&progress, Liveness::Alive, Duration::from_millis(500)),
        Step::Send(Signal::Kill)
    );
}

#[test]
fn a_gone_or_replaced_process_ends_the_close_without_claiming_a_send_it_never_made() {
    for outcome in [Sent::AlreadyGone, Sent::Replaced] {
        let mut fresh = Progress::default();
        assert_eq!(
            record_sent(&mut fresh, Signal::Term, outcome, Duration::ZERO, SECOND),
            Some(false)
        );
    }
}

#[test]
fn a_term_sent_before_the_process_is_replaced_remains_a_delivered_close() {
    let mut progress = termed(Duration::ZERO, SECOND);
    assert_eq!(
        record_sent(
            &mut progress,
            Signal::Kill,
            Sent::Replaced,
            TERM_GRACE,
            SECOND
        ),
        Some(true)
    );
}

#[test]
fn a_refused_signal_is_not_delivered_when_nothing_was_sent_and_unverified_after_a_term() {
    let refused = || {
        AdapterError::new(ErrorCode::ActionFailed, "refused")
            .with_disposition(DeliverySemantics::not_delivered())
    };
    let before = send_error(refused(), &Progress::default());
    assert_eq!(before.code, ErrorCode::ActionFailed);
    assert_eq!(before.disposition, DeliverySemantics::not_delivered());
    let after = send_error(refused(), &termed(Duration::ZERO, SECOND));
    assert_eq!(after.disposition, DeliverySemantics::delivered_unverified());
}

#[test]
fn an_expiry_is_not_delivered_before_any_signal_and_unverified_after_one() {
    let timeout = || AdapterError::timeout("Operation exceeded its deadline");
    let before = expired(timeout(), &request(), &Progress::default());
    assert_eq!(before.code, ErrorCode::Timeout);
    assert_eq!(before.disposition, DeliverySemantics::not_delivered());
    let after = expired(timeout(), &request(), &termed(Duration::ZERO, SECOND));
    assert_eq!(after.code, ErrorCode::Timeout);
    assert_eq!(after.disposition, DeliverySemantics::delivered_unverified());
}

#[cfg(target_os = "linux")]
mod real_process {
    use std::io::BufRead;
    use std::process::{Child, Command, Stdio};
    use std::time::Instant;

    use agent_desktop_core::Deadline;

    use super::super::{Target, close};
    use super::request;
    use crate::system::process::process_facts::lookup;
    use crate::system::process::process_lookup::Lookup;

    fn spawn(script: &str) -> Child {
        Command::new("/bin/sh")
            .arg("-c")
            .arg(script)
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn")
    }

    fn instance_of(child: &Child) -> String {
        for _ in 0..200 {
            if let Lookup::Found(facts) = lookup(child.id()) {
                return facts.instance;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("child never became readable");
    }

    fn run(
        child: &Child,
        instance: &str,
        budget_ms: u64,
    ) -> Result<bool, agent_desktop_core::AdapterError> {
        let target = Target {
            pid: child.id(),
            instance,
            deadline: Deadline::detached_after(budget_ms).expect("deadline"),
            started: Instant::now(),
        };
        close(&target, &request())
    }

    #[test]
    fn a_process_that_exits_on_term_is_closed() {
        let mut child = spawn("exec sleep 30");
        let instance = instance_of(&child);
        assert!(run(&child, &instance, 10_000).expect("closes"));
        assert!(child.wait().expect("reaped").code().is_none());
    }

    #[test]
    fn a_process_that_ignores_term_is_killed_after_the_grace() {
        let mut child = spawn("trap '' TERM; echo ready; while :; do sleep 1; done");
        let mut ready = String::new();
        std::io::BufReader::new(child.stdout.as_mut().expect("piped"))
            .read_line(&mut ready)
            .expect("ready line");
        let instance = instance_of(&child);
        let began = Instant::now();
        assert!(run(&child, &instance, 10_000).expect("closes"));
        assert!(began.elapsed() >= super::super::TERM_GRACE);
        child.wait().expect("reaped");
    }

    #[test]
    fn a_stopped_process_is_killed() {
        let mut child = spawn("exec sleep 30");
        let instance = instance_of(&child);
        Command::new("kill")
            .args(["-STOP", &child.id().to_string()])
            .status()
            .expect("stop");
        assert!(run(&child, &instance, 10_000).expect("closes"));
        child.wait().expect("reaped");
    }

    #[test]
    fn a_process_that_already_left_is_closed_without_a_signal() {
        let mut child = spawn("exit 0");
        let instance = instance_of(&child);
        child.wait().expect("reaped");
        assert!(!run(&child, &instance, 10_000).expect("benign"));
    }

    #[test]
    fn a_process_id_that_is_not_the_instance_is_left_alone() {
        let mut child = spawn("exec sleep 30");
        let stale = format!("{}:1", "0".repeat(32));
        assert!(!run(&child, &stale, 10_000).expect("benign"));
        assert!(child.try_wait().expect("polled").is_none());
        child.kill().expect("cleanup");
        child.wait().expect("reaped");
    }
}
