//! One node's evidence, read at one moment.

use agent_desktop_core::LocatorEvidence;

use super::walker::TreeSource;
use crate::actions::click_container::{
    AncestorFacts, extend_known_actions, is_click_candidate, walk_has_container_item,
};
use crate::tree::properties::ElementProperties;
use crate::tree::properties::property_ids::TreeProperty;

/// A node's properties, its evidence and the count of reads that failed.
pub(super) struct Observation {
    pub(super) properties: ElementProperties,
    pub(super) evidence: LocatorEvidence,
    pub(super) read_failures: u64,
}

impl Observation {
    pub(super) fn facts(&self) -> AncestorFacts {
        AncestorFacts::of(&self.properties)
    }
}

/// Reads `node`'s evidence and advertises the container click its ancestors
/// make possible.
pub(super) fn observe<S: TreeSource>(
    source: &S,
    node: &S::Node,
    passed: &[AncestorFacts],
) -> Observation {
    let (properties, mut evidence, read_failures) = source.evidence(node);
    evidence.ref_evidence.available_actions = extend_known_actions(
        std::mem::replace(
            &mut evidence.ref_evidence.available_actions,
            agent_desktop_core::LocatorField::Unknown,
        ),
        is_click_candidate(
            properties.is_true(TreeProperty::GridItemAvailable),
            &evidence.role,
        ),
        || walk_has_container_item(passed),
    );
    Observation {
        properties,
        evidence,
        read_failures,
    }
}
