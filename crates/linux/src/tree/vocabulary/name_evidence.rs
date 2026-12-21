use super::identity::{GTK_SWITCH_ROLE_NAME, is_gtk_switch};
use super::label_read::LabelOutcome;
use super::role_numbers::{APPLICATION, is_text_input};
use crate::tree::properties::field::{AttributeRead, first_xml_role, has_key, non_blank};
use crate::tree::{Field, NodeProperties};
use agent_desktop_core::{
    LocatorField, NameEvidence, NameSlotStatus, NodeDescriptor, SlotStatus, name_is_borrowed,
    resolve_description, resolve_name,
};

fn text_of(field: &Field<String>) -> Option<String> {
    field.non_blank().cloned()
}

fn slot_of<T>(field: &Field<T>) -> SlotStatus {
    NameSlotStatus::uncertain_if(field.is_unread())
}

fn label_slot(name: &Field<String>, label: &LabelOutcome) -> SlotStatus {
    if name.non_blank().is_some() {
        return SlotStatus::Suppressed;
    }
    if name.is_unread() {
        return SlotStatus::Uncertain;
    }
    match label {
        LabelOutcome::Text(_) => SlotStatus::Certain,
        LabelOutcome::Unlabelled => SlotStatus::Suppressed,
        LabelOutcome::Failed => SlotStatus::Uncertain,
    }
}

fn description_of(
    properties: &NodeProperties,
    role: &Field<u32>,
    placeholder: &PlaceholderRead,
) -> (Option<String>, SlotStatus) {
    match role {
        Field::Present(number) if *number == APPLICATION => (None, SlotStatus::Suppressed),
        Field::Present(_) => match placeholder {
            PlaceholderRead::Description(_) => (None, SlotStatus::Suppressed),
            _ => (
                text_of(&properties.description),
                slot_of(&properties.description),
            ),
        },
        Field::Absent | Field::NotRequested | Field::Failed(_) => (None, SlotStatus::Uncertain),
    }
}

fn placeholder_slot(placeholder: &PlaceholderRead) -> SlotStatus {
    match placeholder {
        PlaceholderRead::Uncertain => SlotStatus::Uncertain,
        _ => SlotStatus::Certain,
    }
}

/// The name and the description of a node, resolved by core's one precedence,
/// and whether the name is a `LabelledBy` target's text.
/// `Name` is the toolkit's own computed name, so a `LabelledBy` target is
/// admitted only when `Name` is blank; the other slots do not apply to AT-SPI.
pub(crate) fn name_fields(
    properties: &NodeProperties,
    role: &Field<u32>,
    placeholder: &PlaceholderRead,
    label: &LabelOutcome,
) -> (LocatorField<String>, LocatorField<String>, bool) {
    let (description, description_status) = description_of(properties, role, placeholder);
    let evidence = NameEvidence {
        native_title: text_of(&properties.name),
        labelled_by_text: match label {
            LabelOutcome::Text(text) => Some(text.clone()),
            LabelOutcome::Unlabelled | LabelOutcome::Failed => None,
        },
        description,
        placeholder: placeholder.text().map(str::to_owned),
        explicit_label: None,
        static_value: None,
        child_label: None,
    };
    let status = NameSlotStatus {
        native_title: slot_of(&properties.name),
        labelled_by_text: label_slot(&properties.name, label),
        description: description_status,
        placeholder: placeholder_slot(placeholder),
        explicit_label: SlotStatus::Suppressed,
        static_value: SlotStatus::Suppressed,
        child_label: SlotStatus::Suppressed,
    };
    (
        resolve_name(&evidence, &status),
        resolve_description(&evidence, &status),
        name_is_borrowed(&evidence, &status),
    )
}

fn subrole(
    role: &Field<u32>,
    role_name: &Field<String>,
    attributes: &AttributeRead,
) -> Option<String> {
    first_xml_role(attributes).or_else(|| {
        is_gtk_switch(role, role_name, attributes).then(|| GTK_SWITCH_ROLE_NAME.to_owned())
    })
}

fn classes(attributes: &AttributeRead, in_web_document: bool) -> Vec<String> {
    if !in_web_document {
        return Vec::new();
    }
    non_blank(attributes, "class")
        .map(|value| value.split_whitespace().map(str::to_owned).collect())
        .unwrap_or_default()
}

/// The presentation descriptors of a node. Every field is a positive claim:
/// a failed read contributes nothing. `GetRoleName` is a toolkit-local string,
/// so the one GTK pair it is matched on is gated on the `toolkit` attribute.
pub(crate) fn descriptors(
    role: &Field<u32>,
    role_name: &Field<String>,
    placeholder: &PlaceholderRead,
    attributes: &AttributeRead,
    in_web_document: bool,
) -> NodeDescriptor {
    NodeDescriptor {
        subrole: subrole(role, role_name, attributes),
        role_description: non_blank(attributes, "roledescription").map(str::to_owned),
        placeholder: placeholder.text().map(str::to_owned),
        dom_classes: classes(attributes, in_web_document),
        ..Default::default()
    }
}

const WEB_KEYS: [&str; 3] = ["tag", "xml-roles", "toolkit"];

/// Where a node's placeholder comes from, or that it has none or could not
/// be told. One function decides it for both the name evidence and the
/// descriptor, so the two cannot diverge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PlaceholderRead {
    Attribute(String),
    Description(String),
    Absent,
    Uncertain,
}

impl PlaceholderRead {
    pub(crate) fn text(&self) -> Option<&str> {
        match self {
            Self::Attribute(text) | Self::Description(text) => Some(text),
            Self::Absent | Self::Uncertain => None,
        }
    }
}

fn carries_a_toolkit_marker(attributes: &AttributeRead) -> bool {
    WEB_KEYS.iter().any(|key| has_key(attributes, key))
}

fn description_as_placeholder(properties: &NodeProperties, role: &Field<u32>) -> PlaceholderRead {
    let text_input = match role {
        Field::Present(number) => is_text_input(*number),
        Field::Absent | Field::NotRequested | Field::Failed(_) => {
            return PlaceholderRead::Uncertain;
        }
    };
    if !text_input {
        return PlaceholderRead::Absent;
    }
    if let Some(text) = properties.description.non_blank() {
        return PlaceholderRead::Description(text.clone());
    }
    if properties.description.is_unread() {
        PlaceholderRead::Uncertain
    } else {
        PlaceholderRead::Absent
    }
}

/// Chromium keeps the placeholder in the `placeholder` attribute, Gecko in
/// `placeholder-text`, and Qt in `Description` of a text input whose
/// attributes show neither a web nor a GTK origin. GTK `Description` is a
/// tooltip and stays a description. A failed attribute read leaves the
/// placeholder uncertain and reclassifies nothing.
pub(crate) fn read_placeholder(
    properties: &NodeProperties,
    role: &Field<u32>,
    attributes: &AttributeRead,
) -> PlaceholderRead {
    if attributes.is_unread() {
        return PlaceholderRead::Uncertain;
    }
    for key in ["placeholder", "placeholder-text"] {
        if let Some(text) = non_blank(attributes, key) {
            return PlaceholderRead::Attribute(text.to_owned());
        }
    }
    if carries_a_toolkit_marker(attributes) {
        return PlaceholderRead::Absent;
    }
    description_as_placeholder(properties, role)
}

#[cfg(test)]
#[path = "name_evidence_tests.rs"]
mod name_evidence_tests;

#[cfg(test)]
#[path = "descriptor_tests.rs"]
mod descriptor_tests;
