//! Which properties one walk reads, chosen by what the walk is for.

use agent_desktop_core::EvidenceRequirements;

use super::property_ids::TreeProperty;

/// The property set a walk requests from the provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadSet {
    /// The whole walk set: everything a snapshot publishes.
    Full,
    /// Only what identifies an element: role, name, description, value,
    /// identifiers and the child structure. Geometry, states and actions are
    /// not read, so they stay unknown for the whole walk.
    Identity,
}

/// What identity evidence is built from, and why each property is here.
///
/// - Role: `ControlType`, refined by `ToggleAvailable`, `ExpandCollapseAvailable`,
///   `SelectionAvailable`, `GridItemAvailable`, `TableItemAvailable`,
///   `ValueAvailable` with `ValueIsReadOnly`, `WindowAvailable` and `IsDialog`.
/// - Name and description: `Name`, `FullDescription` and `HelpText` (its
///   fallback), `LabeledBy` (a borrowed name) and `IsPassword`, which withholds
///   any of them from a secure field.
/// - Value, which the stable name can use: `Value`, `RangeValue` for a control
///   that has a range and no text value, and `ClassName`, which
///   decides whether a RichEdit paragraph mark is dropped from it.
/// - Identifiers: `AutomationId`.
pub const IDENTITY_SET: [TreeProperty; 20] = [
    TreeProperty::Name,
    TreeProperty::AutomationId,
    TreeProperty::ClassName,
    TreeProperty::HelpText,
    TreeProperty::FullDescription,
    TreeProperty::LabeledBy,
    TreeProperty::Value,
    TreeProperty::RangeValue,
    TreeProperty::IsPassword,
    TreeProperty::IsDialog,
    TreeProperty::ControlType,
    TreeProperty::ValueIsReadOnly,
    TreeProperty::ToggleAvailable,
    TreeProperty::ExpandCollapseAvailable,
    TreeProperty::SelectionAvailable,
    TreeProperty::ValueAvailable,
    TreeProperty::RangeValueAvailable,
    TreeProperty::WindowAvailable,
    TreeProperty::GridItemAvailable,
    TreeProperty::TableItemAvailable,
];

impl ReadSet {
    /// The set a walk uses.
    ///
    /// A Chromium root always reads the full set: whether a node is a
    /// transparent wrapper depends on the actions it advertises, so the shape
    /// of its tree depends on properties the identity set leaves out.
    pub fn for_walk(identity_only: bool, chromium_provenance: bool) -> Self {
        if identity_only && !chromium_provenance {
            Self::Identity
        } else {
            Self::Full
        }
    }

    /// The set a walk needs to answer the evidence it will be asked for.
    ///
    /// `root` describes depth zero and `descendants` everything below it. Both
    /// are consulted because one walk builds one set for every node it visits,
    /// so a requirement only one of them carries still decides the whole walk.
    /// The Chromium gate is [`ReadSet::for_walk`]'s, for its reason: a wrapper's
    /// shape depends on actions the identity set leaves out.
    pub fn for_evidence(
        root: EvidenceRequirements,
        descendants: EvidenceRequirements,
        chromium_provenance: bool,
    ) -> Self {
        if !chromium_provenance && identity_suffices(root) && identity_suffices(descendants) {
            Self::Identity
        } else {
            Self::Full
        }
    }

    pub fn properties(self) -> &'static [TreeProperty] {
        match self {
            Self::Full => &TreeProperty::WALK_SET,
            Self::Identity => &IDENTITY_SET,
        }
    }

    pub fn reads_geometry_states_and_actions(self) -> bool {
        self == Self::Full
    }
}

/// Whether the identity set answers everything one requirement set asks for.
///
/// The identity set carries role, name, description, value and identifiers, so
/// the five flags naming those are answered by it whatever they say. The four it
/// cannot answer are named here: geometry, states, and the actions and
/// descriptors that a full read derives from the pattern properties it leaves
/// out. A requirement for any of those forbids the identity set, and nothing
/// else does.
fn identity_suffices(requirements: EvidenceRequirements) -> bool {
    !requirements.states
        && !requirements.ref_evidence.bounds
        && !requirements.ref_evidence.actions
        && !requirements.ref_evidence.descriptors
}

#[cfg(test)]
#[path = "read_set_tests.rs"]
mod tests;
