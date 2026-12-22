use agent_desktop_core::EvidenceRequirements;

use super::{IDENTITY_SET, ReadSet};
use crate::tree::properties::property_ids::TreeProperty;

#[test]
fn every_identity_property_is_in_the_walk_set() {
    for property in IDENTITY_SET {
        assert!(
            TreeProperty::WALK_SET.contains(&property),
            "{} is read by the identity walk but not by the full walk",
            property.as_str()
        );
    }
}

#[test]
fn the_gate_of_every_identity_property_is_read_with_it() {
    for property in IDENTITY_SET {
        if let Some(gate) = property.gate() {
            assert!(
                IDENTITY_SET.contains(&gate),
                "{} is read without its gate {}",
                property.as_str(),
                gate.as_str()
            );
        }
    }
}

#[test]
fn the_identity_set_leaves_geometry_states_and_actions_unread() {
    for property in [
        TreeProperty::BoundingRectangle,
        TreeProperty::IsOffscreen,
        TreeProperty::LegacyDefaultAction,
        TreeProperty::LegacyState,
        TreeProperty::LegacyValue,
        TreeProperty::InvokeAvailable,
        TreeProperty::SelectionItemIsSelected,
    ] {
        assert!(!IDENTITY_SET.contains(&property), "{}", property.as_str());
    }
}

#[test]
fn only_a_non_chromium_identity_walk_reads_the_identity_set() {
    assert_eq!(ReadSet::for_walk(true, false), ReadSet::Identity);
    assert_eq!(ReadSet::for_walk(true, true), ReadSet::Full);
    assert_eq!(ReadSet::for_walk(false, false), ReadSet::Full);
    assert_eq!(
        ReadSet::Full.properties().len(),
        TreeProperty::WALK_SET.len()
    );
    assert_eq!(ReadSet::Identity.properties().len(), IDENTITY_SET.len());
}

/// The requirement set a `find --count` presents: every identity slot a
/// locator can name, and none of the four surfaces the identity set cannot
/// answer. Written out rather than derived from a request so the test states
/// what a count read needs instead of restating `for_evidence`.
fn identity_requirements() -> EvidenceRequirements {
    EvidenceRequirements {
        role: true,
        name: true,
        description: true,
        value: true,
        identifiers: true,
        ..EvidenceRequirements::default()
    }
}

/// One of those requirements with a single surface added, so a test names the
/// surface it forbids instead of restating the whole set.
fn identity_needing(mutate: impl FnOnce(&mut EvidenceRequirements)) -> EvidenceRequirements {
    let mut requirements = identity_requirements();
    mutate(&mut requirements);
    requirements
}

#[test]
fn a_count_only_read_uses_the_identity_set() {
    let requirements = identity_requirements();
    assert_eq!(
        ReadSet::for_evidence(requirements, requirements, false),
        ReadSet::Identity
    );
}

/// Each of the four surfaces the identity set leaves out is named
/// individually: a requirement for any one of them on either end of the walk
/// returns the full set, because one walk builds one set for every node it
/// visits.
#[test]
fn any_requirement_the_identity_set_cannot_answer_forces_the_full_set() {
    for forbidden in [
        identity_needing(|requirements| requirements.states = true),
        identity_needing(|requirements| requirements.ref_evidence.bounds = true),
        identity_needing(|requirements| requirements.ref_evidence.actions = true),
        identity_needing(|requirements| requirements.ref_evidence.descriptors = true),
    ] {
        assert_eq!(
            ReadSet::for_evidence(forbidden, identity_requirements(), false),
            ReadSet::Full,
            "required at the root: {forbidden:?}"
        );
        assert_eq!(
            ReadSet::for_evidence(identity_requirements(), forbidden, false),
            ReadSet::Full,
            "required below the root: {forbidden:?}"
        );
    }
}

#[test]
fn a_snapshot_read_uses_the_full_set() {
    let snapshot = EvidenceRequirements::snapshot();
    assert_eq!(
        ReadSet::for_evidence(snapshot, snapshot, false),
        ReadSet::Full
    );
}

#[test]
fn a_chromium_root_reads_the_full_set_whichever_evidence_it_was_asked_for() {
    let requirements = identity_requirements();
    assert_eq!(
        ReadSet::for_evidence(requirements, requirements, true),
        ReadSet::Full
    );
}
