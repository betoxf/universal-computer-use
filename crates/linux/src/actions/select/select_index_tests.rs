use super::*;

use crate::tree::properties::toolkit_id::ToolkitId;

fn toolkit(name: &str) -> ToolkitId {
    ToolkitId {
        name: Some(name.into()),
        version: Some("4.14.5".into()),
        ..Default::default()
    }
}

fn kind_of(error: &AdapterError) -> &str {
    error
        .details
        .as_ref()
        .and_then(|details| details["kind"].as_str())
        .unwrap_or_default()
}

#[test]
fn a_toolkit_that_promises_indices_is_trusted_and_gtk4_is_not() {
    assert!(supports_indices(&toolkit("Qt")));
    assert!(!supports_indices(&toolkit("GTK")));
}

#[test]
fn a_row_the_child_at_its_index_does_not_name_is_stale() {
    assert_eq!(judge_index(2, Some(true)).unwrap(), 2);
    for named in [Some(false), None] {
        let error = judge_index(2, named).unwrap_err();
        assert_eq!(error.code, ErrorCode::StaleRef);
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    }
}

#[test]
fn an_unproven_index_is_a_non_retryable_refusal_with_its_kind() {
    let error = unproven();
    assert_eq!(error.code, ErrorCode::ActionNotSupported);
    assert_eq!(kind_of(&error), UNPROVEN_INDEX_KIND);
    assert_eq!(error.details.unwrap()["retryable"], false);
}

#[test]
fn a_plain_write_never_reads_the_count_or_widens_the_gtk4_refusal() {
    for counted in [None, Some(false), Some(true)] {
        assert_eq!(gate(IndexProof::Toolkit, false, counted), Gate::Refuse);
    }
    assert_eq!(gate(IndexProof::Toolkit, true, None), Gate::Proceed);
}

#[test]
fn the_toolkit_proof_is_preferred_and_the_count_is_read_only_without_one() {
    assert_eq!(gate(IndexProof::ToolkitOrCount, true, None), Gate::Proceed);
    assert_eq!(
        gate(IndexProof::ToolkitOrCount, false, None),
        Gate::NeedCount
    );
    assert_eq!(
        gate(IndexProof::ToolkitOrCount, false, Some(true)),
        Gate::Proceed
    );
    assert_eq!(
        gate(IndexProof::ToolkitOrCount, false, Some(false)),
        Gate::Refuse
    );
}

#[test]
fn each_write_policy_accepts_only_the_index_proof_it_needs() {
    for accessible in [true, false] {
        for counted in [false, true] {
            let plain = gate(IndexProof::Toolkit, accessible, Some(counted));
            assert_eq!(plain == Gate::Proceed, accessible);
            let counting = gate(IndexProof::ToolkitOrCount, accessible, Some(counted));
            assert_eq!(counting == Gate::Proceed, accessible || counted);
        }
    }
}

#[test]
fn a_transient_cell_recreated_at_another_address_is_still_the_child_at_its_index() {
    let original = AtspiElement::new(":1.2", "/original", 7);
    let recreated = (":1.2".to_owned(), "/recreated".to_owned());
    assert!(child_names_item(&recreated, &original, || true));
    assert!(!child_names_item(&recreated, &original, || false));
    let same = (":1.2".to_owned(), "/original".to_owned());
    assert!(child_names_item(&same, &original, || {
        panic!("a child at the item's own address reads nothing")
    }));
}
