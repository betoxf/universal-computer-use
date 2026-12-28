use agent_desktop_core::{AdapterError, ErrorCode, LocatorEvidence};
use zbus::Connection;

use crate::tree::properties::absence::Liveness;

use super::projection::{project_identity_node, project_node};
use crate::system::REGISTRY_ROOT_PATH;
use crate::tree::capabilities::value_read::ValueRead;
use crate::tree::properties::field::ReadPurpose;
use crate::tree::properties::toolkit_trust::{read_toolkit, reports_view_ids};
use crate::tree::vocabulary::identity::may_take_id_attribute;
use crate::tree::walk::walker_expand::read_observed;
use crate::tree::{AtspiElement, LabelOutcome, RawNode, WalkLimits};

/// One node read once: the walk's own read, the evidence it projects to, and
/// whether the node's role call answered in time.
#[derive(Debug, Clone)]
pub(crate) struct NodeEvidence {
    pub(crate) read: ObservedRead,
    pub(crate) evidence: LocatorEvidence,
    pub(crate) liveness: Liveness,
}

fn missing_ancestry() -> AdapterError {
    AdapterError::new(
        ErrorCode::InvalidArgs,
        "The element handle carries no window frame, so its web context is unknown",
    )
    .with_details(serde_json::json!({ "kind": "invalid_native_handle", "platform": "linux" }))
}

/// A handle that came from a walk or a descent names the window frame it sits
/// under. One without it is refused: reading it would guess whether a web
/// document encloses it, and the guess decides whether its DOM identifier is
/// read at all.
pub(crate) fn require_ancestry(element: &AtspiElement) -> Result<(), AdapterError> {
    element.frame().map(|_| ()).ok_or_else(missing_ancestry)
}

#[cfg(test)]
/// The evidence of a node read for `element`, in the web context the element
/// carries, with its element token on bus instance `guid`.
pub(crate) fn evidence_for(
    read: &ObservedRead,
    element: &AtspiElement,
    guid: &str,
) -> LocatorEvidence {
    evidence_under(read, element, &WalkLimits::default(), guid)
}

fn evidence_under(
    read: &ObservedRead,
    element: &AtspiElement,
    limits: &WalkLimits,
    guid: &str,
) -> LocatorEvidence {
    project_node(read, element.in_web_document(), limits, guid)
}

async fn limits_for(
    connection: &Connection,
    element: &AtspiElement,
    read: &ObservedRead,
) -> WalkLimits {
    let mut limits = WalkLimits::default();
    if may_take_id_attribute(
        &read.node.properties.accessible_id,
        &read.node.attributes,
        element.in_web_document(),
    ) {
        let root = AtspiElement::new(element.bus_name(), REGISTRY_ROOT_PATH, element.pid());
        if let Ok(toolkit) = read_toolkit(connection, &root).await {
            limits.root.view_ids = reports_view_ids(&toolkit);
        }
    }
    limits
}

/// Reads the requested fresh fields through the snapshot projection. Fields
/// outside the request remain unknown.
pub(crate) async fn read_evidence(
    connection: &Connection,
    element: &AtspiElement,
    purpose: ReadPurpose,
) -> Result<NodeEvidence, AdapterError> {
    require_ancestry(element)?;
    let (read, liveness) = read_observed(
        connection,
        element,
        WalkLimits::default().max_field_bytes,
        purpose,
        WalkLimits::default().max_children,
    )
    .await?;
    let guid = connection.server_guid().as_str();
    let limits = limits_for(connection, element, &read).await;
    let evidence = if purpose == ReadPurpose::Identity {
        project_identity_node(&read, element.in_web_document(), &limits, guid)
    } else {
        evidence_under(&read, element, &limits, guid)
    };
    Ok(NodeEvidence {
        read,
        evidence,
        liveness,
    })
}

/// Everything read for one node of an observation: the raw node, the text of
/// its label when its name is blank, and its value when its role carries one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ObservedRead {
    pub(crate) node: RawNode,
    pub(crate) label: LabelOutcome,
    pub(crate) value: ValueRead,
    /// The text a nameless node shows through its first descendant. Identity
    /// only: it is never the node's name.
    pub(crate) content: Option<String>,
    /// The rectangle a ref can store as evidence and the frame it is measured
    /// in, when the node's own screen rectangle is not provable. `None` means
    /// the node's own extents are screen evidence.
    pub(crate) evidence_bounds: Option<(crate::tree::Extents, agent_desktop_core::BoundsSpace)>,
}

impl ObservedRead {
    /// A node whose every read failed, kept in place so the walk can go on.
    pub(crate) fn unreadable(element: AtspiElement, detail: &str) -> Self {
        Self {
            node: RawNode::unreadable(element, detail),
            label: LabelOutcome::Unlabelled,
            value: ValueRead::absent(),
            content: None,
            evidence_bounds: None,
        }
    }

    /// A node read without a label or a value.
    #[cfg(test)]
    pub(crate) fn plain(node: RawNode) -> Self {
        Self {
            node,
            label: LabelOutcome::Unlabelled,
            value: ValueRead::absent(),
            content: None,
            evidence_bounds: None,
        }
    }
}

/// What a write can change on a node, each part `None` when it was not read.
/// Focus, showing and any armed state never count: they move without the
/// write having done anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Observation {
    pub(in crate::tree) checked: Option<bool>,
    pub(in crate::tree) expanded: Option<bool>,
    pub(in crate::tree) selected: Option<bool>,
    pub(in crate::tree) pressed: Option<bool>,
    pub(in crate::tree) value: Option<Option<String>>,
    pub(in crate::tree) name: Option<Option<String>>,
    pub(in crate::tree) child_count: Option<usize>,
}

fn differs<T: PartialEq>(now: &Option<T>, before: &Option<T>) -> Option<bool> {
    Some(now.as_ref()? != before.as_ref()?)
}

impl Observation {
    /// Whether any part both readings share differs: `Some(true)` as soon as
    /// one does, `Some(false)` only when every part was read both times and
    /// none differs, `None` when an unread part leaves it undecided.
    pub(crate) fn changed_since(&self, before: &Observation) -> Option<bool> {
        let verdicts = [
            differs(&self.checked, &before.checked),
            differs(&self.expanded, &before.expanded),
            differs(&self.selected, &before.selected),
            differs(&self.pressed, &before.pressed),
            differs(&self.value, &before.value),
            differs(&self.name, &before.name),
            differs(&self.child_count, &before.child_count),
        ];
        if verdicts.contains(&Some(true)) {
            Some(true)
        } else if verdicts.contains(&None) {
            None
        } else {
            Some(false)
        }
    }
}

#[cfg(test)]
#[path = "node_evidence_tests.rs"]
mod tests;
