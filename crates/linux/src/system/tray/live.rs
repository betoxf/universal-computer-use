use super::menu_layout::LayoutEntry;
use super::node_evidence::{ITEM_ROLE, fresh, identifiers, item_states, name_field};
use super::{TrayTarget, call, item, menu_layout, node_evidence};
use agent_desktop_core::{
    AdapterError, Deadline, ElementState, LiveElement, LiveIdentity, LocatorField, LocatorStats,
    ObservationRoot, ObservationSource, ObservedSubtree, ObservedTree,
};

fn tray_state(role: &str, states: Vec<String>, enabled: bool, passive: bool) -> ElementState {
    ElementState {
        role: role.to_owned(),
        states: item_states(passive, states),
        value: None,
        enabled: Some(enabled),
        hidden: Some(passive),
        offscreen: None,
    }
}

pub(super) fn entry_state(entry: &LayoutEntry, role: &str, passive: bool) -> ElementState {
    tray_state(
        role,
        node_evidence::states_of(entry),
        entry.enabled,
        passive,
    )
}

pub(crate) fn element(
    target: &TrayTarget,
    deadline: Deadline,
) -> Result<LiveElement, AdapterError> {
    let connection = call::session(deadline)?;
    call::require_owner(&connection, &target.owner, deadline)?;
    let evidence = item::read(&connection, target, deadline)?;
    let (name, element_state, actions) = if let Some(menu) = target.menu_path.as_deref() {
        let layout = menu_layout::read(&connection, &target.owner, menu, deadline)?;
        let entry = menu_layout::find(&layout, target)?;
        (
            entry.label.clone(),
            entry_state(entry, node_evidence::role_of(entry), evidence.passive),
            node_evidence::entry_actions(entry),
        )
    } else {
        (
            evidence.title,
            tray_state(ITEM_ROLE, Vec::new(), true, evidence.passive),
            node_evidence::actions(&evidence.methods),
        )
    };
    Ok(LiveElement {
        identity: LiveIdentity {
            name: name_field(&name),
            description: LocatorField::Absent,
            identifiers: identifiers(target),
        },
        state: element_state,
        states_complete: true,
        bounds: None,
        available_actions: actions,
    })
}

/// The tree rooted at one tray item or menu entry: that node alone, read live
/// and carrying the identity that names it. A locator that selected the node
/// is hydrated from it.
pub(crate) fn observe(
    target: &TrayTarget,
    root: ObservationRoot<'_>,
    deadline: Deadline,
) -> Result<ObservedTree, AdapterError> {
    let LiveElement {
        identity,
        state,
        available_actions,
        ..
    } = element(target, deadline)?;
    let evidence = fresh(
        &state.role,
        identity.name,
        target,
        state.states,
        available_actions,
    );
    let subtree = ObservedSubtree::new(evidence, Vec::new(), true, None);
    ObservedTree::from_roots(
        vec![subtree],
        ObservationSource::from_root(&root, root.surface()),
        LocatorStats::default(),
        true,
    )
}

#[cfg(test)]
#[path = "observe_tests.rs"]
mod observe_tests;
#[cfg(test)]
#[path = "live_state_tests.rs"]
mod tests;
