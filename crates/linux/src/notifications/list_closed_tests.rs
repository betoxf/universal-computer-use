use super::*;
use crate::notifications::peer::Rig;
use crate::notifications::stage::{Log, Spec, closed_until_opened, lease, log, reading, spec};
use crate::tree::test_support::helpers::deadline;
use agent_desktop_core::{DeliverySemantics, InteractionPolicy};

fn world_of_log(log: &Log, specs: &[Spec]) -> Rig {
    Rig::new(log, vec![reading(specs)])
}

#[test]
fn a_headed_list_opens_a_closed_list_reads_it_and_closes_it_again() {
    let log = log();
    let world = world_of_log(&log, &[spec("Mail", "a"), spec("Chat", "b")]);
    let listed = list_in(
        &closed_until_opened(&world),
        &NotificationFilter::default(),
        InteractionPolicy::headed(),
        deadline(5_000),
        Some(&lease(60_000)),
    )
    .expect("listed");
    assert_eq!(listed.len(), 2);
    assert!(log.borrow().iter().any(|line| line == "open"));
    assert!(log.borrow().iter().any(|line| line == "close"));
    assert!(!world.showing.get());
}

#[test]
fn a_headless_list_refuses_a_closed_list_and_opens_nothing() {
    let log = log();
    let world = world_of_log(&log, &[spec("Mail", "a")]);
    for (policy, lease) in [
        (InteractionPolicy::headless(), None),
        (InteractionPolicy::headed(), None),
    ] {
        let error = list_in(
            &closed_until_opened(&world),
            &NotificationFilter::default(),
            policy,
            deadline(5_000),
            lease,
        )
        .expect_err("refused");
        assert_eq!(error.code, ErrorCode::ActionNotSupported);
        assert_eq!(
            error.details.as_ref().expect("details")["kind"],
            "message_list_closed"
        );
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
        assert!(
            error
                .suggestion
                .as_deref()
                .is_some_and(|text| text.contains("--headed"))
        );
    }
    assert!(!log.borrow().iter().any(|line| line == "open"));
}

#[test]
fn an_open_list_is_read_as_it_is() {
    let log = log();
    let world = world_of_log(&log, &[spec("Mail", "a")]).adopted();
    let listed = list_in(
        &closed_until_opened(&world),
        &NotificationFilter::default(),
        InteractionPolicy::headed(),
        deadline(5_000),
        Some(&lease(60_000)),
    )
    .expect("listed");
    assert_eq!(listed.len(), 1);
    assert!(
        !log.borrow()
            .iter()
            .any(|line| line == "open" || line == "close")
    );
}
