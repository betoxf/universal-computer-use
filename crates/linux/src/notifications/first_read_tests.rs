use agent_desktop_core::{
    DismissAllNotificationsRequest, DismissNotificationRequest, ErrorCode, InteractionPolicy,
    NotificationActionRequest, NotificationIdentity,
};

use crate::notifications::action::action_in;
use crate::notifications::dismiss::{dismiss_all_in, dismiss_in};
use crate::notifications::peer::Rig;
use crate::notifications::stage::{Log, closed_until_opened, lease, log, reading, spec};

fn identity(title: &str) -> NotificationIdentity {
    NotificationIdentity {
        expected_app: Some("Mail".to_owned()),
        expected_title: Some(title.to_owned()),
    }
}

fn said(log: &Log, line: &str) -> bool {
    log.borrow().iter().any(|said| said == line)
}

#[test]
fn a_dismissal_opens_a_closed_list_closes_the_entry_and_closes_the_list() {
    let log = log();
    let world = Rig::new(&log, vec![reading(&[spec("Mail", "a")]), reading(&[])]);
    let wanted = identity("a");
    let dismissed = dismiss_in(
        &closed_until_opened(&world),
        DismissNotificationRequest {
            index: 1,
            app_filter: None,
            identity: &wanted,
            policy: InteractionPolicy::headed(),
        },
        &lease(60_000),
    )
    .expect("dismissed");
    assert_eq!(dismissed.title, "a");
    assert_eq!(world.clicks(), ["/Mail_a/close"]);
    assert!(said(&log, "open") && said(&log, "close"));
    assert!(!world.showing.get());
}

#[test]
fn an_action_refused_after_opening_a_closed_list_closes_it_again() {
    let log = log();
    let world = Rig::new(&log, vec![reading(&[spec("Mail", "a")])]);
    let wanted = identity("a");
    let error = action_in(
        &closed_until_opened(&world),
        NotificationActionRequest {
            index: 1,
            identity: &wanted,
            action_name: "Reply",
            policy: InteractionPolicy::headed(),
        },
        &lease(60_000),
    )
    .expect_err("not offered");
    assert_eq!(error.code, ErrorCode::ActionNotSupported);
    assert!(world.clicks().is_empty());
    assert!(said(&log, "open") && said(&log, "close"));
    assert!(!world.showing.get());
}

#[test]
fn a_dismiss_all_opens_a_closed_list_clears_it_and_closes_it() {
    let log = log();
    let world = Rig::new(
        &log,
        vec![
            reading(&[spec("Mail", "a1"), spec("Mail", "a2")]),
            reading(&[spec("Mail", "a2")]),
            reading(&[]),
        ],
    );
    let (dismissed, failures) = dismiss_all_in(
        &closed_until_opened(&world),
        DismissAllNotificationsRequest {
            app_filter: None,
            policy: InteractionPolicy::headed(),
        },
        &lease(60_000),
    )
    .expect("cleared");
    assert_eq!(dismissed.len(), 2);
    assert!(failures.is_empty());
    assert!(said(&log, "open") && said(&log, "close"));
    assert!(!world.showing.get());
}

#[test]
fn a_dismiss_all_of_a_closed_empty_list_closes_what_it_opened() {
    let log = log();
    let world = Rig::new(&log, vec![reading(&[])]);
    let (dismissed, failures) = dismiss_all_in(
        &closed_until_opened(&world),
        DismissAllNotificationsRequest {
            app_filter: None,
            policy: InteractionPolicy::headed(),
        },
        &lease(60_000),
    )
    .expect("nothing to clear");
    assert!(dismissed.is_empty() && failures.is_empty());
    assert!(world.clicks().is_empty());
    assert!(said(&log, "open") && said(&log, "close"));
    assert!(!world.showing.get());
}
