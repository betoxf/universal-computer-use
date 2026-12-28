use super::*;
use agent_desktop_core::DeclaredEffect;
use std::cell::Cell;

#[test]
fn select_descent_stops_reading_children_at_the_depth_cap() {
    let reads = Cell::new(0);
    let read = || {
        reads.set(reads.get() + 1);
        Ok(Vec::new())
    };

    boundary_children(MAX_SELECT_DEPTH - 1, SelectSearch::MenuItem, read).expect("below the cap");
    assert_eq!(reads.get(), 1);

    let capped = boundary_children(MAX_SELECT_DEPTH, SelectSearch::MenuItem, read)
        .expect("menu search ends quietly at the cap");
    assert!(capped.is_empty());
    assert_eq!(reads.get(), 1);

    let leaf = boundary_children(MAX_SELECT_DEPTH, SelectSearch::Collection, read)
        .expect("a collection leaf at the cap is not an overflow");
    assert!(leaf.is_empty());
    assert_eq!(reads.get(), 2);
}

#[test]
fn menu_items_are_pressed_without_setting_selected_first() {
    let selected_calls = Cell::new(0);
    let press_calls = Cell::new(0);

    let verified = deliver_candidate(
        false,
        || {
            selected_calls.set(selected_calls.get() + 1);
            Ok(DeliveryOutcome::NotDelivered)
        },
        || {
            press_calls.set(press_calls.get() + 1);
            Ok(true)
        },
    )
    .expect("menu candidate delivery");

    assert_eq!(
        verified,
        DeliveryOutcome::Delivered(DeliveryObservation::Unverified)
    );
    assert_eq!(selected_calls.get(), 0);
    assert_eq!(press_calls.get(), 1);
}

#[test]
fn uncertain_collection_selection_never_falls_back_to_press() {
    for disposition in [
        DeliverySemantics::uncertain(),
        DeliverySemantics::delivered_unverified(),
    ] {
        let presses = Cell::new(0);
        let result = deliver_candidate(
            true,
            || {
                Err(
                    AdapterError::new(ErrorCode::ActionFailed, "write uncertainty")
                        .with_disposition(disposition),
                )
            },
            || {
                presses.set(presses.get() + 1);
                Ok(true)
            },
        );
        assert_eq!(result.unwrap_err().disposition, disposition);
        assert_eq!(presses.get(), 0);
    }
}

#[test]
fn select_chooses_from_its_own_open_menu_and_refuses_another_controls_menu_undelivered() {
    assert!(!needs_opening(true, || panic!("own menu is enough")).unwrap());
    assert!(needs_opening(false, || Ok(false)).unwrap());
    let refusal = needs_opening(false, || Ok(true)).unwrap_err();
    assert_eq!(refusal.code, ErrorCode::ActionFailed);
    assert_eq!(refusal.disposition, DeliverySemantics::not_delivered());
}

#[test]
fn a_failed_select_claims_delivery_only_when_it_opened_the_menu() {
    let not_found = || {
        AdapterError::timeout("no item").with_details(serde_json::json!({
            "kind": "select_menu_item_not_found",
        }))
    };
    assert_eq!(
        failed_selection(true, not_found()).disposition,
        DeliverySemantics::delivered_unverified()
    );
    assert_eq!(
        failed_selection(false, not_found()).disposition,
        DeliverySemantics::not_delivered()
    );
    let pressed = AdapterError::new(ErrorCode::ActionFailed, "press uncertain")
        .with_disposition(DeliverySemantics::uncertain());
    assert_eq!(
        failed_selection(false, pressed).disposition,
        DeliverySemantics::uncertain()
    );
}

#[test]
fn a_menu_read_that_fails_after_the_press_leaves_the_selection_unverified() {
    let deadline = Deadline::standard().unwrap();
    assert!(
        !menu_closed_after_press(
            || Err(AdapterError::new(ErrorCode::AppUnresponsive, "node budget")),
            deadline
        )
        .unwrap()
    );
    assert!(menu_closed_after_press(|| Ok(false), deadline).unwrap());
}

#[test]
fn a_collection_item_already_selected_sends_nothing_and_reports_satisfied() {
    let presses = Cell::new(0);
    let outcome = deliver_candidate(
        true,
        || Ok(DeliveryOutcome::Satisfied),
        || {
            presses.set(presses.get() + 1);
            Ok(true)
        },
    )
    .expect("already selected");

    assert_eq!(outcome, DeliveryOutcome::Satisfied);
    assert_eq!(presses.get(), 0);
}

#[test]
fn a_terminal_selection_write_failure_is_never_masked_by_the_policy() {
    let predicts = Cell::new(0);
    let presses = Cell::new(0);
    let error = deliver_collection_candidate(
        InteractionPolicy::headless(),
        || Err(AdapterError::permission_denied()),
        || {
            predicts.set(predicts.get() + 1);
            None
        },
        || {
            presses.set(presses.get() + 1);
            Ok(true)
        },
    )
    .unwrap_err();

    assert_eq!(error.code, ErrorCode::PermDenied);
    assert_eq!(predicts.get(), 0, "a terminal failure is not re-decided");
    assert_eq!(presses.get(), 0);
}

#[test]
fn a_headless_collection_can_press_an_unselected_candidate_only_with_a_front_guard() {
    for kind in [None, Some("shows_menu")] {
        let presses = Cell::new(0);
        let result = deliver_collection_candidate(
            InteractionPolicy::headless(),
            || Ok(DeliveryOutcome::NotDelivered),
            || {
                kind.map(|kind| DeclaredEffect {
                    effect: Effect::FocusSteal,
                    kind,
                })
            },
            || {
                presses.set(presses.get() + 1);
                Ok(true)
            },
        );
        if cfg!(feature = "ucu") {
            assert_eq!(
                result.unwrap(),
                DeliveryOutcome::Delivered(DeliveryObservation::Unverified)
            );
            assert_eq!(presses.get(), 1);
            continue;
        }
        let error = result.unwrap_err();
        assert_eq!(error.code, ErrorCode::PolicyDenied);
        assert_eq!(
            error.details.expect("details")["kind"],
            kind.unwrap_or("activates_item")
        );
        assert_eq!(presses.get(), 0, "a refused press fallback sends no press");
    }
}

#[test]
fn a_headed_collection_presses_the_candidate_it_could_not_select() {
    let presses = Cell::new(0);
    let outcome = deliver_collection_candidate(
        InteractionPolicy::headed(),
        || Ok(DeliveryOutcome::NotDelivered),
        || None,
        || {
            presses.set(presses.get() + 1);
            Ok(true)
        },
    )
    .expect("headed press fallback");

    assert_eq!(
        outcome,
        DeliveryOutcome::Delivered(DeliveryObservation::Unverified)
    );
    assert_eq!(presses.get(), 1);
}

#[test]
fn a_selection_write_that_delivers_never_asks_for_an_activation() {
    let predicts = Cell::new(0);
    let presses = Cell::new(0);
    let outcome = deliver_collection_candidate(
        InteractionPolicy::headless(),
        || Ok(DeliveryOutcome::Delivered(DeliveryObservation::Verified)),
        || {
            predicts.set(predicts.get() + 1);
            None
        },
        || {
            presses.set(presses.get() + 1);
            Ok(true)
        },
    )
    .expect("selection write");

    assert_eq!(
        outcome,
        DeliveryOutcome::Delivered(DeliveryObservation::Verified)
    );
    assert_eq!(predicts.get(), 0);
    assert_eq!(presses.get(), 0);
}
