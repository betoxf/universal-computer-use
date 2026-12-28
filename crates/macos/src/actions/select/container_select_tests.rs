use agent_desktop_core::{
    AdapterError, DeliveryObservation, DeliveryOutcome, DeliverySemantics, ErrorCode,
};

use super::role_activates_by_selection;

#[test]
fn a_spreadsheet_cell_is_a_selection_target_in_its_own_right() {
    for role in ["cell", "row", "treeitem", "option", "tab", "listitem"] {
        assert!(role_activates_by_selection(role));
    }
    for role in ["button", "textfield", "checkbox", "group", "table"] {
        assert!(!role_activates_by_selection(role));
    }
}

#[test]
fn a_selection_that_appears_after_the_write_is_verified_and_one_that_never_does_is_not() {
    let deadline = agent_desktop_core::Deadline::standard().unwrap();
    let mut reads = 0;
    let budget = super::super::selection_write::FULL_SETTLE;
    assert!(super::settled_within(deadline, budget, || {
        reads += 1;
        reads == 3
    }));
    assert!(!super::settled_within(deadline, budget, || false));
}

#[test]
fn uncertain_selection_failure_stops_while_not_delivered_keeps_trying() {
    let mut uncertain_attempts = 0;
    let uncertain = super::first_delivered([0, 1], |_| {
        uncertain_attempts += 1;
        Err(AdapterError::new(ErrorCode::ActionFailed, "uncertain")
            .with_disposition(DeliverySemantics::uncertain()))
    })
    .unwrap_err();
    assert_eq!(uncertain_attempts, 1);
    assert_eq!(uncertain.disposition, DeliverySemantics::uncertain());

    let mut safe_attempts = 0;
    let outcome = super::first_delivered([false, true], |succeeds| {
        safe_attempts += 1;
        if succeeds {
            Ok(DeliveryOutcome::Delivered(DeliveryObservation::Verified))
        } else {
            Err(AdapterError::new(ErrorCode::ActionFailed, "refused")
                .with_disposition(DeliverySemantics::not_delivered()))
        }
    })
    .unwrap();
    assert_eq!(
        outcome,
        DeliveryOutcome::Delivered(DeliveryObservation::Verified)
    );
    assert_eq!(safe_attempts, 2);
}
