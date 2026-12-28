use super::*;
use crate::locator::live_locator::test_support::{evidence, node, tree};

#[test]
fn selected_hydration_preserves_window_geometry_and_refuses_unread_or_mixed_frames() {
    use crate::{BoundsSpace, LocatorField, Rect};
    let bounds = Rect {
        x: 10.0,
        y: 20.0,
        width: 80.0,
        height: 30.0,
    };
    let query = LocatorQuery::default();
    let mut observed = node(0, evidence("button", None), vec![], &[]);
    observed.evidence.ref_evidence.bounds = LocatorField::Unknown;
    observed.evidence.ref_evidence.window_bounds = LocatorField::Known(bounds);
    let source = tree(vec![observed.clone()], vec![0], true).source;
    let mut entry = super::super::materialize::ref_entry(&observed, &source, &query);
    assert_eq!(entry.geometry.bounds_space, Some(BoundsSpace::Window));
    assert!(evidence_complete(&query, &observed, BoundsSpace::Window));
    assert!(anchor_matches(&entry, &observed, false));

    observed.evidence.ref_evidence.window_bounds = LocatorField::Known(Rect { x: 110.0, ..bounds });
    observed.evidence.ref_evidence.bounds = LocatorField::Known(bounds);
    assert!(!anchor_matches(&entry, &observed, false));
    observed.evidence.ref_evidence.bounds = LocatorField::Unknown;
    for window in [LocatorField::Unknown, LocatorField::Absent] {
        observed.evidence.ref_evidence.window_bounds = window;
        assert!(!evidence_complete(&query, &observed, BoundsSpace::Window));
        assert!(!anchor_matches(&entry, &observed, false));
    }
    observed.evidence.ref_evidence.window_bounds = LocatorField::Unknown;
    observed.evidence.ref_evidence.bounds = LocatorField::Known(bounds);
    assert!(!evidence_complete(&query, &observed, BoundsSpace::Window));
    observed.evidence.ref_evidence.window_bounds = LocatorField::Known(bounds);
    observed.evidence.ref_evidence.bounds = LocatorField::Unknown;
    entry.geometry.bounds_space = Some(BoundsSpace::Screen);
    assert!(!evidence_complete(&query, &observed, BoundsSpace::Screen));
    assert!(!anchor_matches(&entry, &observed, false));
}

#[test]
fn a_positional_retained_object_is_not_hydration_identity() {
    let mut observed = evidence("textfield", None);
    observed.identifiers = observed.identifiers.with_retained_object("host:1".into());
    let observed = node(0, observed, vec![], &[]);
    let tree = tree(vec![observed.clone()], vec![0], true);
    let entry =
        super::super::materialize::ref_entry(&observed, &tree.source, &LocatorQuery::default());
    assert!(!anchor_matches(&entry, &observed, false));
    let mut replacement = observed;
    replacement.evidence.identifiers = crate::IdentifierEvidence::absent();
    assert!(!anchor_matches(&entry, &replacement, false));
    replacement.evidence.identifiers =
        crate::IdentifierEvidence::absent().with_retained_object("host:2".into());
    assert!(!anchor_matches(&entry, &replacement, false));
}

#[test]
fn a_landing_whose_element_token_died_matches_by_the_recorded_identity() {
    let mut original = evidence("radiobutton", Some("Notifications"));
    original.identifiers = original.identifiers.with_element_token("dead-token");
    let original = node(0, original, vec![], &[1]);
    let tree = tree(vec![original.clone()], vec![0], true);
    let entry =
        super::super::materialize::ref_entry(&original, &tree.source, &LocatorQuery::default());
    assert!(crate::refs::ref_identity::element_token(&entry).is_some());

    let mut fresh = original;
    fresh.evidence.identifiers =
        crate::IdentifierEvidence::absent().with_element_token("new-token");
    assert!(anchor_matches(&entry, &fresh, false));

    fresh.evidence.name = crate::LocatorField::Known("Wi-Fi".into());
    assert!(!anchor_matches(&entry, &fresh, false));
}

#[test]
fn a_matching_live_element_token_anchors_even_without_capture_proof_or_bounds() {
    let mut original = evidence("button", None);
    original.identifiers = original.identifiers.with_element_token("live-token");
    let original = node(0, original, vec![], &[0]);
    let tree = tree(vec![original.clone()], vec![0], true);
    let entry =
        super::super::materialize::ref_entry(&original, &tree.source, &LocatorQuery::default());
    assert!(entry.geometry.bounds_hash.is_none());
    assert!(anchor_matches(&entry, &original, false));
}

#[test]
fn a_reused_grid_cell_token_with_changed_text_is_rejected() {
    let mut original = evidence("cell", Some("alpha"));
    original.identifiers = crate::IdentifierEvidence::typed(
        [crate::ElementIdentifier::grid_cell(1, 0)],
        Some(0),
        true,
    )
    .with_element_token("cell-token");
    let original = node(0, original, vec![], &[0]);
    let tree = tree(vec![original.clone()], vec![0], true);
    let entry =
        super::super::materialize::ref_entry(&original, &tree.source, &LocatorQuery::default());
    assert!(anchor_matches(&entry, &original, false));

    let mut shifted = original;
    shifted.evidence.name = crate::LocatorField::Known("beta".into());
    assert!(!anchor_matches(&entry, &shifted, false));
}

#[test]
fn an_unproven_entry_is_anchored_by_the_token_its_landing_reads_back() {
    use crate::{BoundsSpace, LocatorField, Rect};
    let mut original = evidence("textfield", None);
    original.identifiers = original.identifiers.with_element_token("live-token");
    original.ref_evidence.window_bounds = LocatorField::Known(Rect {
        x: 1.0,
        y: 2.0,
        width: 30.0,
        height: 10.0,
    });
    let original = node(0, original, vec![], &[1]);
    let tree = tree(vec![original.clone()], vec![0], true);
    let mut entry =
        super::super::materialize::ref_entry(&original, &tree.source, &LocatorQuery::default());
    entry.geometry.bounds_space = Some(BoundsSpace::Window);

    let mut landed = original;
    landed.evidence.ref_evidence.window_bounds = LocatorField::Absent;
    assert!(anchor_matches(&entry, &landed, false));

    landed.evidence.identifiers =
        crate::IdentifierEvidence::absent().with_element_token("other-token");
    assert!(!anchor_matches(&entry, &landed, false));
    landed.evidence.identifiers = crate::IdentifierEvidence::absent();
    assert!(!anchor_matches(&entry, &landed, false));
}
