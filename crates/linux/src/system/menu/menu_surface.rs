use super::inventory::Inventory;
use super::menu_popup::{self, Node};
use crate::system::SharedBus;
use crate::system::bus::window_id;
use crate::tree::AtspiElement;
use crate::tree::menu::menu_context::MenuContext;
use agent_desktop_core::{
    AdapterError, Deadline, ErrorCode, SnapshotSurface, SurfaceInfo, WindowInfo,
};

pub(crate) struct MenuPopup {
    pub(crate) root: AtspiElement,
    pub(crate) top_level: bool,
    pub(crate) items: usize,
    pub(crate) context: MenuContext,
}

/// What a scan for open popups reads: the walk of one window and the
/// top-level children of its application root.
pub(in crate::system) trait PopupReader {
    fn window(&mut self) -> Result<Option<Node>, AdapterError>;
    fn top_levels(&mut self) -> Result<Vec<Node>, AdapterError>;
    fn incomplete(&self) -> bool;
}

/// The menu surface kinds this session can snapshot.
pub(crate) fn supported() -> Vec<SnapshotSurface> {
    vec![SnapshotSurface::Menu]
}

fn popup_of(found: crate::system::menu::menu_surface::Found<'_>) -> MenuPopup {
    MenuPopup {
        root: found.root.payload.node.element.clone(),
        top_level: found.top_level,
        items: found.items,
        context: MenuContext::from_walk(found.root),
    }
}

/// Scans once for the popups open in the window and among the top-level
/// children of its application. A popup of GTK 4 shows about 270 ms after the
/// action that opened it, so an empty answer right after an action does not
/// prove that no popup is open; `wait --menu` waits for one.
pub(in crate::system) fn find_popups(
    reader: &mut impl PopupReader,
) -> Result<Vec<MenuPopup>, AdapterError> {
    let mut popups = Vec::new();
    let mut unread = false;
    if let Some(frame) = reader.window()? {
        unread |= !popup_read_complete(&frame);
        if menu_popup::top_level(&frame).is_none() {
            popups.extend(menu_popup::in_window(&frame).into_iter().map(popup_of));
        }
    }
    let windows = reader.top_levels()?;
    unread |= windows.iter().any(|window| !popup_read_complete(window));
    popups.extend(
        windows
            .iter()
            .filter_map(menu_popup::top_level)
            .map(popup_of),
    );
    if unread && popups.is_empty() {
        return Err(AdapterError::timeout(
            "The menu inventory could not be read in full",
        ));
    }
    Ok(popups)
}

fn inventory(reader: &mut impl PopupReader) -> Result<Vec<MenuPopup>, AdapterError> {
    let popups = find_popups(reader)?;
    if reader.incomplete() {
        return Err(AdapterError::timeout(
            "The menu inventory could not be read in full",
        ));
    }
    Ok(popups)
}

pub(in crate::system) fn vanished(error: &AdapterError) -> bool {
    matches!(
        error.code,
        ErrorCode::ElementNotFound | ErrorCode::AppNotFound | ErrorCode::WindowNotFound
    )
}

/// The popups open in the window at `path` on `bus_name` and the top-level
/// popups of its application. A window that vanished while it was read has
/// no popups.
pub(crate) fn popups_at(
    bus: &SharedBus,
    window: &AtspiElement,
    deadline: Deadline,
) -> Result<Vec<MenuPopup>, AdapterError> {
    let mut reader = Inventory::new(bus, deadline);
    reader.select(window);
    match inventory(&mut reader) {
        Err(error) if vanished(&error) => Ok(Vec::new()),
        other => other,
    }
}

pub(in crate::system) fn frame_element(window: &WindowInfo) -> Result<AtspiElement, AdapterError> {
    let (bus_name, path) = window_id::decode(&window.id)?;
    Ok(AtspiElement::new(bus_name, path, window.pid.get()))
}

pub(crate) fn popups_of(
    bus: &SharedBus,
    owner: &WindowInfo,
    deadline: Deadline,
) -> Result<Vec<MenuPopup>, AdapterError> {
    let window = frame_element(owner)?;
    popups_at(bus, &window, deadline)
}

/// One `menu` entry for the outermost open popup.
pub(crate) fn entry(popup: &MenuPopup, owner: &WindowInfo) -> SurfaceInfo {
    SurfaceInfo {
        id: owner.id.clone(),
        kind: "menu".to_owned(),
        title: None,
        item_count: Some(popup.items),
        unclassified: Vec::new(),
    }
}

/// The `menu` entries of one process's windows. A popup that is a top-level
/// window of the application belongs to no window in particular, and the
/// window that held the focus loses it to the popup, so it is listed once, on
/// the first window that sees it, and the windows after that skip it.
pub(in crate::system) fn surfaces_of(
    reader: &mut Inventory<'_>,
    owners: &[&WindowInfo],
) -> Result<Vec<SurfaceInfo>, AdapterError> {
    entries_across(owners, |owner| {
        let window = frame_element(owner)?;
        reader.select(&window);
        inventory(reader)
    })
}

fn entries_across(
    owners: &[&WindowInfo],
    mut read: impl FnMut(&WindowInfo) -> Result<Vec<MenuPopup>, AdapterError>,
) -> Result<Vec<SurfaceInfo>, AdapterError> {
    let mut listed = Vec::new();
    let mut claimed = false;
    for owner in owners {
        if let Some(popup) = read(owner)?
            .into_iter()
            .find(|popup| !(claimed && popup.top_level))
        {
            claimed |= popup.top_level;
            listed.push(entry(&popup, owner));
        }
    }
    Ok(listed)
}

pub(crate) fn roots_below(
    bus: &SharedBus,
    opener: &AtspiElement,
    deadline: Deadline,
) -> Option<Vec<AtspiElement>> {
    use crate::tree::menu::observe_menu::{rooted, scan_walk};
    let tree = scan_walk(bus, &rooted(opener), 500, true, deadline).ok()?;
    roots_in_tree(&tree)
}

fn roots_in_tree(tree: &Node) -> Option<Vec<AtspiElement>> {
    use crate::tree::menu::observe_menu::is_cut_short_beyond_pruning;
    if is_cut_short_beyond_pruning(tree) || !popup_read_complete(tree) {
        return None;
    }
    Some(
        menu_popup::popup_roots(tree)
            .into_iter()
            .map(|root| root.payload.node.element.address())
            .collect(),
    )
}

pub(super) fn popup_read_complete(node: &Node) -> bool {
    if node.in_web_document
        || crate::tree::vocabulary::role_numbers::is_web_document(
            node.payload.node.traits.role.present().copied(),
        )
    {
        return true;
    }
    node.payload.node.traits.role.present().is_some()
        && node.payload.node.traits.states.present().is_some()
        && !node.payload.node.properties.name.is_unread()
        && !node.payload.node.children.is_unread()
        && node.children.iter().all(popup_read_complete)
}

pub(in crate::system) struct Found<'a> {
    pub(in crate::system) root: &'a Node,
    pub(in crate::system) top_level: bool,
    pub(in crate::system) items: usize,
}

/// A dialog drawn inside the tree of the window at `window`: the id is the
/// dialog's own address, which no window shares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Nested {
    pub(crate) window: usize,
    pub(crate) id: String,
    pub(crate) title: Option<String>,
}

/// The dialogs a scan of one application's windows found drawn inside them,
/// as titles, and whether every window was read to the end. An incomplete
/// scan still reports what it found: a dialog seen is present, and only a
/// scan that found nothing leaves the presence of a dialog unproven. A blank
/// title is an empty string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::system) struct NestedDialogs {
    pub(in crate::system) titles: Vec<String>,
    pub(in crate::system) complete: bool,
}

#[cfg(test)]
#[path = "menu_surface_tests.rs"]
mod tests;
