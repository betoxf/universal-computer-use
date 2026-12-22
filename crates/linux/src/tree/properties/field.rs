use crate::tree::properties::cell_place::GridRead;
use std::collections::BTreeMap;

/// The outcome of reading one piece of a node: the value, a confirmed
/// absence, a field the read's purpose never asked for, or a failed read. A
/// failure is never turned into a default, and neither is a field that was
/// never requested.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Field<T> {
    Present(T),
    Absent,
    NotRequested,
    Failed(String),
}

impl<T> Field<T> {
    /// Whether a read that was made failed. A field the purpose did not ask for
    /// was never read, so it is not a failure.
    pub(crate) fn is_failed(&self) -> bool {
        matches!(self, Self::Failed(_))
    }

    /// Whether the value is unknown: a failed read, or a read the purpose did
    /// not ask for. Neither one is a confirmed absence.
    pub(crate) fn is_unread(&self) -> bool {
        matches!(self, Self::Failed(_) | Self::NotRequested)
    }

    pub(crate) fn map<U>(self, convert: impl FnOnce(T) -> U) -> Field<U> {
        match self {
            Self::Present(value) => Field::Present(convert(value)),
            Self::Absent => Field::Absent,
            Self::NotRequested => Field::NotRequested,
            Self::Failed(detail) => Field::Failed(detail),
        }
    }

    pub(crate) fn present(&self) -> Option<&T> {
        match self {
            Self::Present(value) => Some(value),
            Self::Absent | Self::NotRequested | Self::Failed(_) => None,
        }
    }
}

impl Field<String> {
    /// Whether the text is empty or absent; a failed or unrequested read is not
    /// blank.
    pub(crate) fn is_blank(&self) -> bool {
        match self {
            Self::Present(text) => text.trim().is_empty(),
            Self::Absent => true,
            Self::NotRequested | Self::Failed(_) => false,
        }
    }

    /// The text when the read succeeded and it is not blank.
    pub(crate) fn non_blank(&self) -> Option<&String> {
        self.present().filter(|text| !text.trim().is_empty())
    }
}

/// The individually read accessible properties of a node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NodeProperties {
    pub(crate) name: Field<String>,
    pub(crate) description: Field<String>,
    pub(crate) child_count: Field<i32>,
    pub(crate) accessible_id: Field<String>,
    pub(crate) grid: GridRead,
}

impl NodeProperties {
    pub(crate) fn failed(detail: &str) -> Self {
        Self {
            name: Field::Failed(detail.to_owned()),
            description: Field::Failed(detail.to_owned()),
            child_count: Field::Failed(detail.to_owned()),
            accessible_id: Field::Failed(detail.to_owned()),
            grid: GridRead::default(),
        }
    }

    /// The properties of a node whose read did not ask for them.
    pub(crate) fn not_requested() -> Self {
        Self {
            name: Field::NotRequested,
            description: Field::NotRequested,
            child_count: Field::NotRequested,
            accessible_id: Field::NotRequested,
            grid: GridRead::default(),
        }
    }
}

/// What a node is: numeric role, role name, state bit words and the
/// interfaces it implements. The numeric role is the portable key; the role
/// name is a toolkit-local string (GTK4 answers ARIA-style labels).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NodeTraits {
    pub(crate) role: Field<u32>,
    pub(crate) role_name: Field<String>,
    pub(crate) states: Field<Vec<u32>>,
    pub(crate) interfaces: Field<Vec<String>>,
}

impl NodeTraits {
    pub(crate) fn failed(detail: &str) -> Self {
        Self {
            role: Field::Failed(detail.to_owned()),
            role_name: Field::Failed(detail.to_owned()),
            states: Field::Failed(detail.to_owned()),
            interfaces: Field::Failed(detail.to_owned()),
        }
    }
}

/// The fields one fresh observation reads; a field it omits stays unrequested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReadPurpose {
    Snapshot,
    Sampling,
    /// A whole-window read that only counts a saved ref's matches: identity
    /// and children, without extents or actions.
    Count,
    /// A walk that answers a query and publishes no ref: everything identity,
    /// wrapper classification and a verdict read, but no extents, because the
    /// request records no rectangle.
    Query,
    /// The fields a ref's fingerprint hashes: role, name, description, value
    /// for the stable name, and identifiers. No extents, actions or children.
    Identity,
    Element,
    State,
    Bounds,
    Value,
    Frame,
    Structure,
    Shape,
    Gate,
}

impl ReadPurpose {
    pub(in crate::tree) fn identity(self) -> bool {
        matches!(
            self,
            Self::Snapshot
                | Self::Sampling
                | Self::Count
                | Self::Identity
                | Self::Element
                | Self::Query
        )
    }

    pub(in crate::tree) fn vocabulary(self) -> bool {
        self.identity() || matches!(self, Self::State | Self::Value)
    }

    pub(in crate::tree) fn value(self) -> bool {
        self.identity() || matches!(self, Self::State | Self::Value)
    }

    pub(in crate::tree) fn bounds(self) -> bool {
        matches!(
            self,
            Self::Snapshot | Self::Element | Self::State | Self::Bounds | Self::Frame
        )
    }

    /// Whether the read carries the action names wrapper classification and
    /// ref allocation decide from, so a walk that only answers a query keeps
    /// them.
    pub(in crate::tree) fn actions(self) -> bool {
        matches!(
            self,
            Self::Snapshot | Self::Sampling | Self::Element | Self::Query
        )
    }

    pub(in crate::tree) fn children(self) -> bool {
        matches!(
            self,
            Self::Snapshot
                | Self::Sampling
                | Self::Count
                | Self::Query
                | Self::Structure
                | Self::Gate
        )
    }
}

pub(crate) type AttributeRead = Field<BTreeMap<String, String>>;

/// The attribute's value when the read succeeded and the value is not blank.
pub(crate) fn non_blank<'a>(attributes: &'a AttributeRead, key: &str) -> Option<&'a str> {
    attributes
        .present()?
        .get(key)
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
}

pub(crate) fn has_key(attributes: &AttributeRead, key: &str) -> bool {
    attributes
        .present()
        .is_some_and(|map| map.contains_key(key))
}

/// The first whitespace-separated token of the `xml-roles` attribute.
pub(crate) fn first_xml_role(attributes: &AttributeRead) -> Option<String> {
    non_blank(attributes, "xml-roles")?
        .split_whitespace()
        .next()
        .map(str::to_ascii_lowercase)
}

#[cfg(test)]
#[path = "read_purpose_tests.rs"]
mod read_purpose_tests;
