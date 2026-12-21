use super::*;
use crate::notifications::peer::Rig;
use crate::notifications::stage::Emission;
use crate::notifications::stage::{DAEMON, Stage, lease, log, reading, spec};
use agent_desktop_core::{ErrorCode, InteractionPolicy, NotificationIdentity};

const FOREIGN: &str = ":1.77";

fn identity() -> NotificationIdentity {
    NotificationIdentity {
        expected_app: Some("Mail".to_owned()),
        expected_title: Some("a".to_owned()),
    }
}

fn request<'a>(
    identity: &'a NotificationIdentity,
    name: &'a str,
    policy: InteractionPolicy,
) -> NotificationActionRequest<'a> {
    NotificationActionRequest {
        index: 1,
        identity,
        action_name: name,
        policy,
    }
}

fn entry(expanded: bool) -> Stage {
    let base = spec("Mail", "a").actions(&["Run A", "Run B"]);
    reading(&[
        if expanded { base.expanded() } else { base },
        spec("Chat", "z"),
    ])
}

fn gone() -> Stage {
    reading(&[spec("Chat", "z")])
}

fn daemon_says(rig: &Rig, ids: &[u32]) {
    rig.on_click
        .borrow_mut()
        .extend(ids.iter().map(|id| Emission {
            sender: DAEMON,
            id: *id,
        }));
}

fn go(world: &Rig, name: &str) -> Result<ActionResult, AdapterError> {
    let who = identity();
    action_in(
        &world.shell(),
        request(&who, name, InteractionPolicy::headed()),
        &lease(60_000),
    )
}

fn evidence_of(result: &ActionResult) -> String {
    result.details.as_ref().expect("details")["evidence"]
        .as_str()
        .expect("text")
        .to_owned()
}

fn unverified() -> agent_desktop_core::DeliverySemantics {
    agent_desktop_core::DeliverySemantics::delivered_unverified()
}

#[test]
fn it_expands_then_clicks_the_named_button() {
    let log = log();
    let world = Rig::new(&log, vec![entry(false), entry(true), gone()]);
    daemon_says(&world, &[7]);
    let result = go(&world, "run b").expect("delivered");
    assert_eq!(world.clicks(), vec!["/Mail_a/expand", "/Mail_a/act/Run_B"]);
    assert_eq!(result.action, "run b");
    assert_eq!(evidence_of(&result), "action_invoked");
}

#[test]
fn an_entry_that_is_already_expanded_is_not_expanded_again() {
    let world = Rig::new(&log(), vec![entry(true), gone()]);
    go(&world, "Run A").expect("delivered");
    assert_eq!(world.clicks(), vec!["/Mail_a/act/Run_A"]);
}

#[test]
fn the_subscription_is_made_before_the_action_click() {
    let log = log();
    let world = Rig::new(&log, vec![entry(false), entry(true), gone()]);
    go(&world, "Run B").expect("delivered");
    let lines = log.borrow().clone();
    let subscribed = lines
        .iter()
        .position(|line| line == "subscribe")
        .expect("subscribed");
    let acted = lines
        .iter()
        .position(|line| line == "click:/Mail_a/act/Run_B")
        .expect("clicked");
    assert!(subscribed < acted);
}

#[test]
fn an_unknown_label_lists_the_available_ones_and_clicks_nothing() {
    let log = log();
    let world = Rig::new(&log, vec![entry(false)]);
    let error = go(&world, "Nope").expect_err("unsupported");
    assert_eq!(error.code, ErrorCode::ActionNotSupported);
    assert_eq!(
        error.details.expect("details")["available_actions"],
        serde_json::json!(["Run A", "Run B"])
    );
    assert!(world.clicks().is_empty());
    assert!(!log.borrow().iter().any(|line| line == "subscribe"));
}

#[test]
fn a_missing_signal_is_delivered_with_the_list_copy_as_evidence() {
    let world = Rig::new(&log(), vec![entry(true), gone()]);
    let result = go(&world, "Run A").expect("delivered");
    assert_eq!(evidence_of(&result), "entry_removed");
    assert_eq!(result.disposition(), unverified());
}

#[test]
fn a_subscription_that_could_not_be_made_does_not_fail_the_click() {
    let mut world = Rig::new(&log(), vec![entry(true), gone()]);
    world.faults.no_listener = true;
    let result = go(&world, "Run A").expect("delivered");
    assert_eq!(evidence_of(&result), "entry_removed");
}

#[test]
fn a_daemon_signal_with_the_target_staying_is_a_failure_that_says_it_was_delivered() {
    let world = Rig::new(&log(), vec![entry(true)]);
    daemon_says(&world, &[7]);
    let error = go(&world, "Run A").expect_err("no id ties the signal to the entry");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(error.disposition, unverified());
}

#[test]
fn a_bystander_leaving_with_the_target_is_not_a_proven_action() {
    let world = Rig::new(&log(), vec![entry(true), reading(&[])]);
    daemon_says(&world, &[7]);
    let error = go(&world, "Run A").expect_err("a bystander left");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(error.disposition, unverified());
    assert!(error.message.contains("other than the target"));
}

#[test]
fn two_notification_ids_after_one_press_do_not_prove_an_entry_that_stays() {
    let world = Rig::new(&log(), vec![entry(true)]);
    daemon_says(&world, &[7, 9]);
    let error = go(&world, "Run A").expect_err("no proof");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(error.disposition, unverified());
    assert!(error.message.contains("stayed in the message list"));
}

#[test]
fn a_signal_of_another_sender_is_not_the_daemons_and_does_not_count() {
    let world = Rig::new(&log(), vec![entry(true)]);
    world.on_click.borrow_mut().push(Emission {
        sender: FOREIGN,
        id: 7,
    });
    let error = go(&world, "Run A").expect_err("a foreign signal proves nothing");
    assert_eq!(error.disposition, unverified());
}

#[test]
fn a_signal_emitted_before_the_subscription_existed_does_not_count() {
    let world = Rig::new(&log(), vec![entry(true)]);
    world.emit(DAEMON, "ActionInvoked", 7);
    std::thread::sleep(std::time::Duration::from_millis(100));
    let error = go(&world, "Run A").expect_err("a stale signal proves nothing");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(error.disposition, unverified());
}

#[test]
fn a_signal_emitted_after_the_subscription_but_before_the_press_does_not_count() {
    let world = Rig::new(&log(), vec![entry(true)]);
    world.after_subscribe.borrow_mut().push(Emission {
        sender: DAEMON,
        id: 7,
    });
    let error = go(&world, "Run A").expect_err("an earlier signal proves nothing");
    assert_eq!(error.disposition, unverified());
}

#[test]
fn a_daemon_that_changed_owner_during_the_press_voids_its_signals() {
    let world = Rig::new(&log(), vec![entry(true)]);
    daemon_says(&world, &[7]);
    *world.owner_after_click.borrow_mut() = Some(":1.50".to_owned());
    let error = go(&world, "Run A").expect_err("another daemon proves nothing");
    assert_eq!(error.disposition, unverified());
}

#[test]
fn an_entry_that_moved_is_not_acted_on() {
    let moved = reading(&[
        spec("New", "n"),
        spec("Mail", "a").actions(&["Run A"]).expanded(),
    ]);
    let world = Rig::new(&log(), vec![entry(true), moved]).staged_by_reads();
    let error = go(&world, "Run A").expect_err("moved");
    assert_eq!(error.code, ErrorCode::NotificationNotFound);
    assert!(world.clicks().is_empty());
}

#[test]
fn a_list_that_cannot_be_read_after_the_click_is_a_delivered_unverified_failure() {
    let mut world = Rig::new(&log(), vec![entry(true), gone()]);
    world.faults.read_after_click = true;
    let error = go(&world, "Run A").expect_err("unconfirmed");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(error.disposition, unverified());
}

#[test]
fn an_expand_control_that_removed_the_entry_is_reported_as_what_it_did() {
    let world = Rig::new(&log(), vec![entry(false), gone()]);
    let error = go(&world, "Run B").expect_err("removed");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert!(error.message.contains("removed the notification instead"));
    assert_eq!(world.clicks(), vec!["/Mail_a/expand"]);
}

#[test]
fn only_a_target_that_left_is_evidence_and_one_id_names_the_action() {
    assert_eq!(evidence(&[7], true), Some("action_invoked"));
    assert_eq!(evidence(&[7, 7], true), Some("action_invoked"));
    assert_eq!(evidence(&[7, 9], true), Some("entry_removed"));
    assert_eq!(evidence(&[], true), Some("entry_removed"));
    assert_eq!(evidence(&[7], false), None);
    assert_eq!(evidence(&[7, 9], false), None);
    assert_eq!(evidence(&[], false), None);
}

#[test]
fn a_release_the_shell_click_reported_is_on_the_notification_action_result() {
    crate::input::held_sweep::tests::run_alone(
        "notifications::action::tests::a_release_the_shell_click_reported_is_on_the_notification_action_result",
        || {
            let world = Rig::new(&log(), vec![entry(true), gone()]);
            let mut shell = world.shell();
            let click = shell.click;
            shell.click = Box::new(move |node, policy, lease| {
                crate::input::held_sweep::note_release_posted();
                click(node, policy, lease)
            });
            let who = identity();
            let result = action_in(
                &shell,
                request(&who, "Run A", InteractionPolicy::headed()),
                &lease(60_000),
            )
            .expect("delivered");
            let details = result.details.expect("details");
            assert_eq!(details["emergency_release_posted"], true);
            assert!(details.get("evidence").is_some(), "the evidence is kept");
        },
    );
}
