use agent_desktop_core::{LiveElement, tree::state};

use super::BusReader;
use crate::tree::element::ancestry::Ancestry;
use crate::tree::properties::toolkit_id::ToolkitId;
use crate::tree::properties::toolkit_trust::{ToolkitKind, kind};
use crate::tree::vocabulary::role_numbers::is_menu_item;
use crate::tree::vocabulary::states::{SHOWING, VISIBLE};
use crate::tree::{AtspiElement, ObservedRead};

/// Whether a Qt menu item is hidden only because its menu is closed while the
/// menu bar entry that owns the menu is showing. Qt answers `Press` on such an
/// item without opening the menu or touching the foreground (wave0 C2: Kate
/// 2/2, KCalc 1/2, zero sentinel events), so it is as reachable as a closed
/// menu item on any platform. The menu bar entry is the first menu ancestor
/// the walk recorded, because a menu bar resets that list.
pub(super) fn closed_qt_item(read: &ObservedRead, toolkit: &ToolkitId) -> bool {
    let item_is_closed = read
        .node
        .traits
        .role
        .present()
        .copied()
        .is_some_and(is_menu_item)
        && read
            .node
            .traits
            .states
            .state_bits()
            .is_some_and(|bits| !bits.has(VISIBLE) && !bits.has(SHOWING));
    item_is_closed && kind(toolkit) == ToolkitKind::Qt
}

pub(super) fn entry_showing(entry: &ObservedRead) -> bool {
    entry
        .node
        .traits
        .states
        .state_bits()
        .is_some_and(|bits| bits.has(SHOWING))
}

/// Whether the item answers while its menu is closed: a closed Qt item whose
/// menu bar entry was read and shows. An entry that was not read proves nothing.
pub(super) fn reachable_while_closed(
    read: &ObservedRead,
    toolkit: &ToolkitId,
    entry: Option<&ObservedRead>,
) -> bool {
    closed_qt_item(read, toolkit) && entry.is_some_and(entry_showing)
}

fn answers_while_closed(
    reader: &mut BusReader<'_>,
    element: &AtspiElement,
    read: &ObservedRead,
    toolkit: &ToolkitId,
) -> bool {
    if !closed_qt_item(read, toolkit) {
        return false;
    }
    let Some(mut entry) = element.ancestry().menu_ancestors().first().cloned() else {
        return false;
    };
    entry.set_ancestry(Ancestry::of(element.frame().cloned(), None, false));
    let entry = reader.read(&entry).ok();
    reachable_while_closed(read, toolkit, entry.as_ref().map(|entry| &entry.read))
}

/// Projects a closed Qt menu item the way a closed menu item reads on every
/// platform: not hidden, with no claim about being on screen, and its bounds
/// kept. The `hidden` state token stays, so a snapshot still shows it closed.
pub(super) fn mark_reachable(live: &mut LiveElement) {
    live.state.hidden = Some(false);
    live.state.offscreen = None;
    live.state.states.retain(|token| token != state::OFFSCREEN);
}

pub(super) fn reach_closed_menu_item(
    reader: &mut BusReader<'_>,
    element: &AtspiElement,
    read: &ObservedRead,
    toolkit: &ToolkitId,
    live: &mut LiveElement,
) {
    if answers_while_closed(reader, element, read, toolkit) {
        mark_reachable(live);
    }
}

#[cfg(test)]
#[path = "closed_menu_tests.rs"]
mod tests;
