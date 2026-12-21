use agent_desktop_core::{DeliveryObservation, DeliveryOutcome};

use super::{Visibility, needs_scroll, scrolled_outcome};

#[test]
fn a_target_already_on_screen_is_never_scrolled_and_every_other_read_is() {
    assert!(!needs_scroll(Visibility::OnScreen));
    assert!(needs_scroll(Visibility::OffScreen));
    assert!(needs_scroll(Visibility::Unread));
}

#[test]
fn each_read_after_a_scroll_lands_in_one_observation() {
    let rows = [
        (Visibility::OnScreen, DeliveryObservation::Verified),
        (Visibility::OffScreen, DeliveryObservation::Unverified),
        (Visibility::Unread, DeliveryObservation::Unread),
    ];
    for (after, observation) in rows {
        assert_eq!(
            scrolled_outcome(true, after),
            DeliveryOutcome::Delivered(observation)
        );
    }
}

#[test]
fn a_ladder_that_finds_the_target_satisfied_does_not_claim_delivery() {
    for after in [
        Visibility::OnScreen,
        Visibility::OffScreen,
        Visibility::Unread,
    ] {
        assert_eq!(scrolled_outcome(false, after), DeliveryOutcome::Satisfied);
    }
}
