use super::role_numbers::CHECK_BOX;
use crate::tree::Field;
use crate::tree::properties::cell_place::CellPlace;
use crate::tree::properties::field::{AttributeRead, non_blank};
use agent_desktop_core::{ElementIdentifier, IdentifierEvidence, IdentifierKind};

fn native_identifier(accessible_id: &Field<String>) -> (Option<ElementIdentifier>, bool) {
    match accessible_id {
        Field::Present(value) => {
            let value = value.trim();
            let identifier = (!value.is_empty()).then(|| ElementIdentifier {
                kind: IdentifierKind::AxIdentifier,
                value: value.to_owned(),
            });
            (identifier, true)
        }
        Field::Absent => (None, true),
        Field::NotRequested | Field::Failed(_) => (None, false),
    }
}

/// The accessible id of a table cell, without the id of its own table. A cell
/// that repeats its table's id names the table, not itself.
pub(crate) fn own_accessible_id(
    accessible_id: &Field<String>,
    place: Option<&CellPlace>,
) -> Field<String> {
    match (accessible_id, place) {
        (Field::Present(value), Some(place))
            if !place.table_id.is_empty() && value.trim() == place.table_id =>
        {
            Field::Absent
        }
        _ => accessible_id.clone(),
    }
}

fn dom_identifier(
    attributes: &AttributeRead,
    in_web_document: bool,
) -> (Option<ElementIdentifier>, bool) {
    if !in_web_document {
        return (None, true);
    }
    match non_blank(attributes, "id") {
        Some(value) => (
            Some(ElementIdentifier {
                kind: IdentifierKind::AxDomIdentifier,
                value: value.to_owned(),
            }),
            true,
        ),
        None => (None, !attributes.is_unread()),
    }
}

fn attribute_native_identifier(attributes: &AttributeRead) -> (Option<ElementIdentifier>, bool) {
    match non_blank(attributes, "id") {
        Some(value) => (
            Some(ElementIdentifier {
                kind: IdentifierKind::AxIdentifier,
                value: value.to_owned(),
            }),
            true,
        ),
        None => (None, !attributes.is_unread()),
    }
}

/// Whether a node might take its `id` attribute as its native id, so a caller
/// reads the toolkit only for such a node.
pub(crate) fn may_take_id_attribute(
    accessible_id: &Field<String>,
    attributes: &AttributeRead,
    in_web_document: bool,
) -> bool {
    let no_accessible_id = match accessible_id {
        Field::Absent => true,
        Field::Present(value) => value.trim().is_empty(),
        Field::NotRequested | Field::Failed(_) => false,
    };
    no_accessible_id && !in_web_document && non_blank(attributes, "id").is_some()
}

/// The developer identifiers of a node. Qt's `AccessibleId` is kept whole,
/// including a chain that ends in a class name: the chain of ancestor object
/// names still tells twins apart, and the strict count decides uniqueness.
/// The DOM `id` counts only inside a web document and is the preferred
/// identifier when both exist. Outside a web document, a node with no
/// `AccessibleId` takes the `id` attribute as its native id only when
/// `root_view_ids` says the application's toolkit reports view ids there (L3-32);
/// the strict count still refuses twins that share one. A node with none is answered-absent; a failed
/// read leaves the evidence incomplete.
pub(crate) fn identifier_evidence(
    accessible_id: &Field<String>,
    attributes: &AttributeRead,
    in_web_document: bool,
    root_view_ids: bool,
) -> IdentifierEvidence {
    let (dom, dom_complete) = dom_identifier(attributes, in_web_document);
    let (mut native, mut native_complete) = native_identifier(accessible_id);
    if native.is_none() && native_complete && root_view_ids && !in_web_document {
        (native, native_complete) = attribute_native_identifier(attributes);
    }
    let found: Vec<ElementIdentifier> = dom.into_iter().chain(native).collect();
    let preferred = if found.is_empty() { None } else { Some(0) };
    IdentifierEvidence::typed(found, preferred, dom_complete && native_complete)
}

/// The identifiers of an unnamed table cell that no developer identifier
/// names: its grid position. A position says where the cell sits, not which
/// cell it is, so the cell's name is the text of its row and a ref records both.
pub(crate) fn with_cell_position(
    evidence: IdentifierEvidence,
    place: Option<&CellPlace>,
) -> IdentifierEvidence {
    match place {
        Some(place) if evidence.identifiers().is_empty() => IdentifierEvidence::typed(
            [ElementIdentifier::grid_cell(place.row, place.column)],
            Some(0),
            evidence.is_complete(),
        ),
        _ => evidence,
    }
}

const GTK_TOOLKIT: &str = "GTK";
pub(crate) const GTK_SWITCH_ROLE_NAME: &str = "switch";

/// Whether a node is a GTK switch. GTK4 reports a switch as a check box whose
/// toolkit-local role name is `switch`; the name means nothing on another
/// toolkit, so the pair is matched only where the `toolkit` attribute is GTK.
pub(crate) fn is_gtk_switch(
    role: &Field<u32>,
    role_name: &Field<String>,
    attributes: &AttributeRead,
) -> bool {
    role.present() == Some(&CHECK_BOX)
        && role_name.present().map(String::as_str) == Some(GTK_SWITCH_ROLE_NAME)
        && non_blank(attributes, "toolkit") == Some(GTK_TOOLKIT)
}

#[cfg(test)]
#[path = "identity_tests.rs"]
mod identity_tests;
