use super::*;
use crate::notifications::peer::Rig;
use crate::notifications::stage::{Spec, Stage, lease, log, reading, spec};
use agent_desktop_core::InteractionPolicy;

fn mixed() -> Vec<Spec> {
    vec![spec("Mail", "a1"), spec("Chat", "b1"), spec("Mail", "a2")]
}

fn request(app: Option<&str>, policy: InteractionPolicy) -> DismissAllNotificationsRequest<'_> {
    DismissAllNotificationsRequest {
        app_filter: app,
        policy,
    }
}

fn staged_removals() -> Vec<Stage> {
    vec![
        reading(&mixed()),
        reading(&[spec("Chat", "b1"), spec("Mail", "a2")]),
        reading(&[spec("Mail", "a2")]),
        reading(&[]),
    ]
}

#[test]
fn without_a_filter_every_entry_is_closed_through_its_own_control() {
    let log = log();
    let world = Rig::new(&log, staged_removals());
    let (dismissed, failures) = dismiss_all_in(
        &world.shell(),
        request(None, InteractionPolicy::headed()),
        &lease(60_000),
    )
    .expect("cleared");
    assert_eq!(dismissed.len(), 3);
    assert!(failures.is_empty());
    assert_eq!(
        world.clicks(),
        ["/Mail_a1/close", "/Chat_b1/close", "/Mail_a2/close"]
    );
}

#[test]
fn the_footer_button_is_never_pressed_whatever_it_is_called() {
    let log = log();
    let mut full = reading(&mixed());
    full.rename_path("/clear", "Clear all notifications");
    let mut stages = staged_removals();
    stages[0] = full;
    let world = Rig::new(&log, stages);
    dismiss_all_in(
        &world.shell(),
        request(None, InteractionPolicy::headed()),
        &lease(60_000),
    )
    .expect("cleared");
    assert!(!world.clicks().iter().any(|path| path == "/clear"));
}

#[test]
fn a_filter_closes_only_that_apps_entries_and_leaves_the_others() {
    let log = log();
    let stages = vec![
        reading(&mixed()),
        reading(&[spec("Chat", "b1"), spec("Mail", "a2")]),
        reading(&[spec("Chat", "b1")]),
    ];
    let world = Rig::new(&log, stages);
    let (dismissed, failures) = dismiss_all_in(
        &world.shell(),
        request(Some("mail"), InteractionPolicy::headed()),
        &lease(60_000),
    )
    .expect("cleared");
    assert_eq!(dismissed.len(), 2);
    assert!(failures.is_empty());
    assert_eq!(world.clicks(), ["/Mail_a1/close", "/Mail_a2/close"]);
}

#[test]
fn an_ignored_close_reports_each_survivor() {
    let log = log();
    let world = Rig::new(&log, vec![reading(&mixed())]);
    let (dismissed, failures) = dismiss_all_in(
        &world.shell(),
        request(None, InteractionPolicy::headed()),
        &lease(60_000),
    )
    .expect("outcome");
    assert!(dismissed.is_empty());
    assert_eq!(failures.len(), 3);
}

#[test]
fn a_notification_that_arrives_during_the_dismissal_is_not_a_failure() {
    let log = log();
    let world = Rig::new(
        &log,
        vec![reading(&[spec("Mail", "a1")]), reading(&[spec("New", "n")])],
    );
    let (dismissed, failures) = dismiss_all_in(
        &world.shell(),
        request(None, InteractionPolicy::headed()),
        &lease(60_000),
    )
    .expect("outcome");
    assert_eq!(dismissed.len(), 1);
    assert!(failures.is_empty());
}

#[test]
fn a_bystander_that_leaves_with_a_target_is_recorded_against_it() {
    let log = log();
    let world = Rig::new(
        &log,
        vec![reading(&mixed()), reading(&[spec("Chat", "b1")])],
    );
    let (_, failures) = dismiss_all_in(
        &world.shell(),
        request(Some("mail"), InteractionPolicy::headed()),
        &lease(60_000),
    )
    .expect("outcome");
    assert!(
        failures
            .iter()
            .any(|failure| failure.message.contains("other than the target"))
    );
}

#[test]
fn a_press_error_is_a_per_entry_failure_not_an_abort() {
    let log = log();
    let mut world = Rig::new(&log, vec![reading(&mixed())]);
    world.faults.click = true;
    let (dismissed, failures) = dismiss_all_in(
        &world.shell(),
        request(Some("mail"), InteractionPolicy::headed()),
        &lease(60_000),
    )
    .expect("outcome");
    assert!(dismissed.is_empty());
    assert_eq!(failures.len(), 2);
}

#[test]
fn a_failure_after_a_sent_press_is_a_delivered_unverified_entry_failure() {
    let log = log();
    let mut world = Rig::new(
        &log,
        vec![
            reading(&[spec("Mail", "a1")]),
            reading(&[spec("Mail", "a1")]),
        ],
    );
    world.faults.click_refused_from = Some(1);
    let (dismissed, failures) = dismiss_all_in(
        &world.shell(),
        request(None, InteractionPolicy::headed()),
        &lease(60_000),
    )
    .expect("outcome");
    assert!(dismissed.is_empty());
    assert_eq!(failures.len(), 1);
    assert_eq!(
        failures[0].disposition,
        agent_desktop_core::DeliverySemantics::delivered_unverified()
    );
}

#[test]
fn an_empty_list_is_cleared_without_opening_it() {
    let log = log();
    let world = Rig::new(&log, vec![reading(&[])]);
    let (dismissed, failures) = dismiss_all_in(
        &world.shell(),
        request(None, InteractionPolicy::headed()),
        &lease(60_000),
    )
    .expect("cleared");
    assert!(dismissed.is_empty() && failures.is_empty());
    assert!(world.clicks().is_empty());
    assert!(!log.borrow().iter().any(|line| line == "open"));
}

#[test]
fn a_list_that_cannot_be_read_after_a_press_is_a_delivered_unverified_failure() {
    let log = log();
    let mut world = Rig::new(&log, vec![reading(&mixed())]);
    world.faults.read_after_click = true;
    let error = dismiss_all_in(
        &world.shell(),
        request(None, InteractionPolicy::headed()),
        &lease(60_000),
    )
    .expect_err("unconfirmed");
    assert_eq!(
        error.disposition,
        agent_desktop_core::DeliverySemantics::delivered_unverified()
    );
}

fn timing_out_after(world: &Rig, good_reads: usize) -> Shell<'_> {
    let reads = std::cell::Cell::new(0usize);
    let Shell {
        daemon,
        read,
        listen,
        showing,
        open,
        close,
        click,
    } = world.shell();
    Shell {
        read: Box::new(move |deadline| {
            reads.set(reads.get() + 1);
            if reads.get() > good_reads {
                return Err(AdapterError::timeout(
                    "The shell tree was not read within the time limit",
                ));
            }
            read(deadline)
        }),
        daemon,
        listen,
        showing,
        open,
        close,
        click,
    }
}

#[test]
fn a_run_that_runs_out_of_time_after_a_close_is_counted_and_never_unknown() {
    let log = log();
    let world = Rig::new(&log, staged_removals());
    let error = dismiss_all_in(
        &timing_out_after(&world, 3),
        request(None, InteractionPolicy::headed()),
        &lease(60_000),
    )
    .expect_err("stopped");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(
        error.disposition,
        agent_desktop_core::DeliverySemantics::delivered_unverified()
    );
    let details = error.details.expect("details");
    assert_eq!(details["kind"], "dismiss_incomplete");
    assert_eq!(details["dismissed_count"], 1);
    assert_eq!(details["remaining_count"], 2);
    assert_eq!(world.clicks(), ["/Mail_a1/close"]);
}

#[test]
fn a_read_that_runs_out_of_time_before_any_close_keeps_its_own_answer() {
    let log = log();
    let world = Rig::new(&log, staged_removals());
    let error = dismiss_all_in(
        &timing_out_after(&world, 1),
        request(None, InteractionPolicy::headed()),
        &lease(60_000),
    )
    .expect_err("stopped");
    assert_eq!(error.code, ErrorCode::Timeout);
    assert!(world.clicks().is_empty());
}
