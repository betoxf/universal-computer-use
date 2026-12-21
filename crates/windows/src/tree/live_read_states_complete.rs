//! Whether the control-state evidence the post-action verifier reads was
//! actually observed.
//!
//! A toggleable role needs a readable `ToggleState`, or a readable
//! `SelectionItem.IsSelected` when the provider answered that it has no Toggle
//! pattern (a radio button), and the expand half needs a readable
//! `ExpandCollapseState` wherever it applies. The predicate is a pure function
//! of the read set and the resolved role, so it needs no UI Automation client
//! and runs on every target.

use agent_desktop_core::tree::roles;

use super::live_read::LiveRead;
use super::properties::property_ids::TreeProperty;
use super::properties::property_outcome::PropertyOutcome;

/// Whether the control-state evidence the post-action verifier reads was
/// actually observed.
///
/// The expand half applies to any element that advertises the pattern, and to
/// an expandable role unless the provider answered that it has no
/// `ExpandCollapse` pattern (a WinForms drop-down list on build 17763 has none,
/// and demanding its state refused every action on it). A failed availability
/// read on a non-expandable role leaves the half unapplied: counting it as
/// unobserved would hold the visibility gate at unknown for an ordinary button
/// whenever one optional read fails. A gate that never opened yields no value,
/// and a defaulted value is not an observation.
pub(super) fn states_are_complete(read: &LiveRead, role: &str) -> bool {
    let toggle_denied = matches!(
        read.properties.get(TreeProperty::ToggleAvailable),
        PropertyOutcome::Known(_)
    ) && !read.properties.is_true(TreeProperty::ToggleAvailable);
    let selection_observed = read
        .properties
        .gated_flag(TreeProperty::SelectionItemIsSelected)
        .is_some();
    let toggle_observed = !roles::is_toggleable_role(role)
        || read
            .properties
            .gated_number(TreeProperty::ToggleState)
            .is_some()
        || (toggle_denied && selection_observed);
    let available = TreeProperty::ExpandCollapseAvailable;
    let advertised = read.properties.is_true(available);
    let expand_applies = match read.properties.get(available) {
        PropertyOutcome::Known(_) => advertised,
        PropertyOutcome::Unknown | PropertyOutcome::Oversize(_) | PropertyOutcome::Absent => {
            roles::is_expandable_role(role)
        }
    };
    let expand_observed = !expand_applies
        || read
            .properties
            .gated_number(TreeProperty::ExpandCollapseState)
            .is_some();
    toggle_observed && expand_observed
}

#[cfg(test)]
#[path = "live_read_states_complete_tests.rs"]
mod tests;
