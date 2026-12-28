//! The container button that answers no action of its own and acts through
//! the toggle it wraps: a toolkit gives a menu button the control that opens
//! its popover as a child, so the container is the object a caller names and
//! the child is what runs the click.

use agent_desktop_core::actions::capability;

use crate::tree::Field;
use crate::tree::capabilities::action_names::capability_of;
use crate::tree::vocabulary::role_numbers::{PUSH_BUTTON, PUSH_BUTTON_MENU, carries_checked};

/// How many children of a container button are inspected: the toggle a
/// container wraps is among the first controls it holds.
pub(crate) const INNER_TOGGLE_SCAN: usize = 4;

/// Whether a node is a button that answers no action of its own, the shape a
/// toolkit gives a container whose child runs the click. A button that
/// advertises no action interface at all answers none either.
pub(crate) fn is_container(role: Option<u32>, actions: &Field<Vec<String>>) -> bool {
    matches!(role, Some(PUSH_BUTTON) | Some(PUSH_BUTTON_MENU))
        && match actions {
            Field::Present(names) => names.is_empty(),
            Field::Absent => true,
            Field::NotRequested | Field::Failed(_) => false,
        }
}

/// Whether a node is a checkable control that advertises a click verb, the
/// child a container button acts through.
pub(crate) fn is_inner_toggle(role: Option<u32>, actions: &Field<Vec<String>>) -> bool {
    role.is_some_and(carries_checked)
        && actions.present().is_some_and(|names| {
            names
                .iter()
                .any(|name| capability_of(name).contains(&capability::CLICK))
        })
}
