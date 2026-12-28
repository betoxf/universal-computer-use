use super::menu_layout::{Layout, LayoutEntry};
use super::{TrayTarget, execute};
use agent_desktop_core::actions::capability;
use agent_desktop_core::tree::state;
use agent_desktop_core::{
    ElementIdentifier, IdentifierEvidence, IdentifierKind, LocatorEvidence, LocatorField,
    LocatorRefEvidence, ObservedSubtree,
};

pub(super) const ITEM_ROLE: &str = "menubutton";
pub(super) const ENTRY_ROLE: &str = "menuitem";
pub(super) const SEPARATOR_ROLE: &str = "separator";
pub(super) fn name_field(name: &str) -> LocatorField<String> {
    if name.is_empty() {
        LocatorField::Absent
    } else {
        LocatorField::Known(name.to_owned())
    }
}

pub(super) fn identifiers(target: &TrayTarget) -> IdentifierEvidence {
    IdentifierEvidence::typed(
        [ElementIdentifier {
            kind: IdentifierKind::RuntimeId,
            value: execute::encode(target),
        }],
        Some(0),
        true,
    )
}

pub(super) fn item_states(passive: bool, mut states: Vec<String>) -> Vec<String> {
    states.retain(|token| token != state::HIDDEN);
    if passive {
        states.push(state::HIDDEN.to_owned());
    }
    states
}

pub(super) fn fresh(
    role: &str,
    name: LocatorField<String>,
    target: &TrayTarget,
    states: Vec<String>,
    actions: Vec<String>,
) -> LocatorEvidence {
    LocatorEvidence {
        role: LocatorField::Known(role.to_owned()),
        name,
        description: LocatorField::Absent,
        value: LocatorField::Absent,
        identifiers: identifiers(target),
        states: LocatorField::Known(states),
        ref_evidence: LocatorRefEvidence {
            bounds: LocatorField::Absent,
            window_bounds: LocatorField::Absent,
            available_actions: LocatorField::Known(actions),
            descriptors: Default::default(),
        },
    }
}

/// The capabilities an item has, from the methods it lists. `Click` means the
/// primary `Activate` and nothing else: `SecondaryActivate` is the middle
/// click, a different action, and never stands in for it.
pub(crate) fn actions(methods: &[String]) -> Vec<String> {
    let lists = |name: &str| methods.iter().any(|method| method == name);
    let mut actions = Vec::new();
    if lists("Activate") {
        actions.push(capability::CLICK.to_owned());
    }
    if lists("ContextMenu") {
        actions.push(capability::RIGHT_CLICK.to_owned());
    }
    actions
}

/// A menu entry other than a separator is clickable, enabled or not: whether
/// it can be picked now is its `enabled` state, which core's gate reads, so a
/// disabled entry gets the same enabled-check answer headless and headed and
/// never a hint to use `--headed` that cannot help.
pub(crate) fn entry_actions(entry: &LayoutEntry) -> Vec<String> {
    if !entry.separator {
        vec![capability::CLICK.to_owned()]
    } else {
        Vec::new()
    }
}

pub(crate) fn states_of(entry: &LayoutEntry) -> Vec<String> {
    let mut states = Vec::new();
    if !entry.enabled {
        states.push(state::DISABLED.to_owned());
    }
    if entry.checked == Some(true) {
        states.push(state::CHECKED.to_owned());
    }
    if entry.submenu {
        states.push(state::HASPOPUP.to_owned());
    }
    states
}

pub(crate) fn role_of(entry: &LayoutEntry) -> &'static str {
    if entry.separator {
        SEPARATOR_ROLE
    } else {
        ENTRY_ROLE
    }
}

fn evidence_of(entry: &LayoutEntry, target: &TrayTarget) -> LocatorEvidence {
    fresh(
        role_of(entry),
        name_field(&entry.label),
        target,
        states_of(entry),
        entry_actions(entry),
    )
}

fn build(
    item: &TrayTarget,
    menu_path: &str,
    entries: &[LayoutEntry],
    labels: &[String],
) -> Vec<ObservedSubtree> {
    entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let mut path = labels.to_vec();
            path.push(entry.label.clone());
            let target = TrayTarget {
                menu_path: Some(menu_path.to_owned()),
                entry_id: Some(entry.id),
                label_path: path.clone(),
                ..item.clone()
            };
            let children = build(item, menu_path, &entry.children, &path);
            ObservedSubtree::new(evidence_of(entry, &target), children, true, None)
                .with_source_child_index(index)
        })
        .collect()
}

/// The entries of a tray item's menu as subtrees, each carrying the persisted
/// identity that names it: owner, object, menu, entry id and label path.
pub(crate) fn subtrees(
    item: &TrayTarget,
    menu_path: &str,
    layout: &Layout,
) -> Vec<ObservedSubtree> {
    build(item, menu_path, &layout.root.children, &[])
}

#[cfg(test)]
#[path = "menu_nodes_tests.rs"]
mod menu_nodes_tests;
#[cfg(test)]
#[path = "node_evidence_tests.rs"]
mod tests;
