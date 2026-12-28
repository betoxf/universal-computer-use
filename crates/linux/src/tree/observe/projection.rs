use crate::tree::placement::Placement;
use crate::tree::placement::snapshot_visibility::{SnapshotVisibility, append_visibility};
use agent_desktop_core::{
    LocatorEvidence, LocatorField, LocatorRefEvidence, LocatorStats, ObservedSubtree, Rect,
};

use crate::system::display::session_capabilities::SessionCapabilities;
use crate::tree::capabilities::action_names::capabilities_in;
use crate::tree::capabilities::value_read::truncate_to_boundary;
use crate::tree::element::ancestry::encode;
use crate::tree::menu::menu_context::MenuContext;
use crate::tree::menu::menu_context::stamp_retained_object;
use crate::tree::vocabulary::resolve_vocabulary;
use crate::tree::vocabulary::states::TRANSIENT;
use crate::tree::{Extents, Field, ObservedRead, Walk, WalkLimits, WalkedNode};

/// The extents as evidence a ref can hold. A rectangle core cannot store (a
/// negative size, or the `INT32_MIN` a toolkit reports for a node off every
/// screen) is the node having no usable extents, not a failed read.
fn bounds_of(extents: &Field<Extents>) -> LocatorField<Rect> {
    match extents {
        Field::Present(extents) => {
            let rect = Rect::from(*extents);
            if rect.validate().is_ok() {
                LocatorField::Known(rect)
            } else {
                LocatorField::Absent
            }
        }
        Field::Absent => LocatorField::Absent,
        Field::NotRequested | Field::Failed(_) => LocatorField::Unknown,
    }
}

fn window_bounds(read: &ObservedRead) -> LocatorField<Rect> {
    match read.evidence_bounds {
        Some((extents, agent_desktop_core::BoundsSpace::Window)) => {
            bounds_of(&Field::Present(extents))
        }
        _ if read.node.extents.is_unread() => LocatorField::Unknown,
        _ => LocatorField::Absent,
    }
}

fn value_of(read: &ObservedRead) -> LocatorField<String> {
    match &read.value.value {
        Field::Present(text) => LocatorField::Known(text.clone()),
        Field::Absent => LocatorField::Absent,
        Field::NotRequested | Field::Failed(_) => LocatorField::Unknown,
    }
}

struct Projector<'a> {
    limits: &'a WalkLimits,
    guid: &'a str,
    stats: LocatorStats,
    session: std::sync::Arc<SessionCapabilities>,
    with_capabilities: bool,
}

impl<'a> Projector<'a> {
    fn new(limits: &'a WalkLimits, guid: &'a str, with_capabilities: bool) -> Self {
        Self {
            limits,
            guid,
            stats: LocatorStats::default(),
            session: SessionCapabilities::current(),
            with_capabilities,
        }
    }

    fn capped(&mut self, field: LocatorField<String>) -> LocatorField<String> {
        match field {
            LocatorField::Known(text) => {
                let (kept, cut) = truncate_to_boundary(text, self.limits.max_field_bytes);
                self.stats.traversal.limits.text_hits += u64::from(cut);
                LocatorField::Known(kept)
            }
            other => other,
        }
    }

    fn failures_of(read: &ObservedRead) -> u64 {
        let label = matches!(read.label, crate::tree::LabelOutcome::Failed);
        (read.node.failures().len()
            + usize::from(read.value.value.is_failed())
            + usize::from(label)) as u64
    }

    fn evidence_of(&mut self, read: &ObservedRead, in_web_document: bool) -> LocatorEvidence {
        let vocabulary = resolve_vocabulary(
            &read.node,
            &read.label,
            in_web_document,
            self.limits.root.view_ids,
        );
        let truncated_value = u64::from(read.value.truncated);
        self.stats.traversal.limits.text_hits += truncated_value;
        let identifiers = vocabulary.identifiers.identifiers().len() as u64;
        self.stats.identifiers.values_observed += identifiers;
        self.stats.identifiers.nodes_with_identifiers += u64::from(identifiers > 0);
        self.stats.identifiers.nodes_with_multiple_identifiers += u64::from(identifiers > 1);
        self.stats.reads.health.native_read_failures += Self::failures_of(read);
        self.stats.reads.counts.action_reads += u64::from(read.node.actions.present().is_some());
        let name = self.capped(vocabulary.name);
        let description = self.capped(vocabulary.description);
        let value = value_of(read);
        let window_bounds = window_bounds(read);
        let bounds = bounds_of(&read.node.extents);
        let mut evidence = LocatorEvidence {
            role: vocabulary.role,
            name,
            description,
            value,
            identifiers: vocabulary.identifiers,
            states: vocabulary.states,
            ref_evidence: LocatorRefEvidence {
                window_bounds,
                bounds,
                available_actions: if self.with_capabilities {
                    capabilities_in(&read.node, &self.session)
                } else {
                    LocatorField::Unknown
                },
                descriptors: vocabulary.descriptor,
            },
        };
        if !is_transient(&read.node)
            && let Some(token) = encode(
                self.guid,
                &read.node.element,
                &evidence,
                read.content.as_deref(),
            )
        {
            evidence.identifiers = evidence.identifiers.clone().with_element_token(&token);
        }
        append_visibility(read, &mut evidence, &Placement::default());
        evidence
    }

    fn subtree(
        &mut self,
        node: WalkedNode<ObservedRead>,
        menu: Option<&MenuContext>,
        visibility: &SnapshotVisibility,
    ) -> ObservedSubtree {
        let mut evidence = self.evidence_of(&node.payload, node.in_web_document);
        visibility.append(&node.payload, &mut evidence);
        let wrapper = crate::tree::walk::wrapper::classify_in(&node.payload, &self.session).wrapper;
        let WalkedNode {
            payload,
            children,
            truncated,
            child_count,
            source_index,
            ..
        } = node;
        if let Some(context) = menu {
            stamp_retained_object(context, &payload, &mut evidence);
        }
        if inherits_click(&payload, &children) {
            inherit_click_capability(&mut evidence);
        }
        let children: Vec<ObservedSubtree> = children
            .into_iter()
            .map(|child| self.subtree(child, menu, visibility))
            .collect();
        ObservedSubtree::new(evidence, children, !truncated, child_count)
            .with_source_child_index(source_index)
            .with_wrapper(wrapper)
    }
}

/// Whether a container button's own empty action list is answered by a child
/// toggle that advertises a click.
fn inherits_click(parent: &ObservedRead, children: &[WalkedNode<ObservedRead>]) -> bool {
    let container = crate::tree::capabilities::inner_toggle::is_container(
        parent.node.traits.role.present().copied(),
        &parent.node.actions,
    );
    container
        && children
            .iter()
            .take(crate::tree::capabilities::inner_toggle::INNER_TOGGLE_SCAN)
            .any(|child| {
                let node = &child.payload.node;
                crate::tree::capabilities::inner_toggle::is_inner_toggle(
                    node.traits.role.present().copied(),
                    &node.actions,
                )
            })
}

/// Records the click a container button inherits from its child toggle, so a
/// ref to the container advertises the action its click performs.
fn inherit_click_capability(evidence: &mut LocatorEvidence) {
    let LocatorField::Known(actions) = &mut evidence.ref_evidence.available_actions else {
        return;
    };
    if actions.is_empty() {
        actions.push(agent_desktop_core::actions::capability::CLICK.to_owned());
    }
}

/// Whether the toolkit marks the object transient: created for one request
/// and free to be destroyed and created again at another address, as a table
/// cell is. The address chain of an element token would go stale, so such an
/// object keeps no token and a ref to it resolves from its capture proof.
fn is_transient(node: &crate::tree::RawNode) -> bool {
    node.traits
        .states
        .state_bits()
        .is_some_and(|bits| bits.has(TRANSIENT))
}

/// The evidence of one node read, exactly as a walk projects it: a ref taken
/// from a snapshot and a node read later through this function agree on every
/// field the node's own reads decide, the element token of bus instance
/// `guid` included.
pub(crate) fn project_node(
    read: &ObservedRead,
    in_web_document: bool,
    limits: &WalkLimits,
    guid: &str,
) -> LocatorEvidence {
    Projector::new(limits, guid, true).evidence_of(read, in_web_document)
}

/// `project_node` for a read that decides identity alone: the capability
/// tokens, and the session they may depend on, are left unknown.
pub(crate) fn project_identity_node(
    read: &ObservedRead,
    in_web_document: bool,
    limits: &WalkLimits,
    guid: &str,
) -> LocatorEvidence {
    Projector::new(limits, guid, false).evidence_of(read, in_web_document)
}

/// Turns a finished walk into core's observed subtree and the statistics of
/// the walk. Every field is known, absent or unknown exactly as it was read:
/// a read that failed is unknown, never an empty value.
#[cfg(test)]
pub(crate) fn project(
    walk: Walk<ObservedRead>,
    limits: &WalkLimits,
) -> (ObservedSubtree, LocatorStats) {
    project_with(walk, limits, None, None, "")
}

/// `project`, with the retained-object stamp of an open menu when `menu` is
/// given, and the element tokens of bus instance `guid`.
pub(crate) fn project_with(
    walk: Walk<ObservedRead>,
    limits: &WalkLimits,
    menu: Option<&MenuContext>,
    displays: Option<&[Extents]>,
    guid: &str,
) -> (ObservedSubtree, LocatorStats) {
    let mut projector = Projector::new(limits, guid, true);
    let counts = walk.counts;
    projector.stats.traversal.nodes_visited = walk.node_count as u64;
    projector.stats.traversal.max_raw_depth = u8::try_from(walk.max_depth).unwrap_or(u8::MAX);
    projector.stats.traversal.max_logical_depth =
        u8::try_from(counts.max_logical_depth).unwrap_or(u8::MAX);
    projector.stats.traversal.web_wrapper_nodes = counts.wrapper_nodes;
    projector.stats.traversal.cycles_skipped = counts.cycles_skipped;
    projector.stats.traversal.limits = counts.limits;
    projector.stats.reads.counts.observation_attempts = 1;
    projector.stats.reads.counts.child_reads = walk.node_count as u64;
    let visibility = SnapshotVisibility::new(&walk.root, displays);
    let subtree = projector.subtree(walk.root, menu, &visibility);
    (subtree, projector.stats)
}

#[cfg(test)]
#[path = "projection_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "projection_failures_tests.rs"]
mod failures_tests;

#[cfg(test)]
#[path = "projection_visibility_tests.rs"]
mod visibility_tests;
