use super::{AXElement, app_menu::invalidated, same_element, surface_read};
use agent_desktop_core::{AdapterError, Deadline, ErrorCode};
use std::rc::Rc;

pub(super) const MAX_SURFACE_NODES: usize = 2_048;

/// How far a surface search opens the elements below its root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ChildExpansion {
    /// A menu hangs directly below the element that shows it, so an element
    /// with more than `ANCHOR_CHILD_LIMIT` children is a content container and
    /// stays closed: reading its items made the search grow with the content
    /// of every window.
    AnchorsOnly,
    /// A popover can hang below a control inside a list or a table row, so
    /// every element is opened. `MAX_SURFACE_NODES` and the deadline still
    /// bound the search, and reaching the limit is reported as incomplete.
    EveryNode,
}

impl ChildExpansion {
    fn opens(self, children: usize) -> bool {
        match self {
            Self::AnchorsOnly => children <= super::surface_inventory::ANCHOR_CHILD_LIMIT,
            Self::EveryNode => true,
        }
    }
}

/// What an element is to a surface search. `Surface` ends the search. A
/// `PopupItem` is a visible menu item outside any landmark whose parent holds
/// a menu drawn without a menu container: the search reports that parent, but
/// only when no real menu turns up anywhere in the application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Hit {
    Other,
    Surface,
    PopupItem,
}

impl From<bool> for Hit {
    fn from(surface: bool) -> Self {
        if surface { Self::Surface } else { Self::Other }
    }
}

/// Breadth-first search below `root` for a transient surface: a menu, or a
/// popover. `expansion` decides how far the search opens the tree, because a
/// menu and a popover hang differently: a menu sits directly below its anchor,
/// while a popover can sit below a control inside a list or a table row.
/// `inspect` gets whether it may return the element's children.
pub(super) fn find_surface_descendant_with<T: Clone, H: Into<Hit>>(
    root: T,
    source: String,
    expansion: ChildExpansion,
    deadline: Deadline,
    mut inspect: impl FnMut(&T, bool) -> Result<(H, Vec<T>), AdapterError>,
) -> Result<Option<(String, T)>, AdapterError> {
    let mut pending = std::collections::VecDeque::from([(source, root, true, None)]);
    let mut popup = None;
    let mut incomplete = None;
    let mut visited = 0_usize;
    while let Some((path, element, expand, parent)) = pending.pop_front() {
        surface_read::ensure_before_deadline(deadline)?;
        visited += 1;
        if visited > MAX_SURFACE_NODES {
            return Err(surface_limit_error());
        }
        let (hit, children) = match inspect(&element, expand) {
            Ok((hit, children)) => (hit.into(), children),
            Err(error) if error.code == ErrorCode::AppUnresponsive && !invalidated(&error) => {
                incomplete.get_or_insert(error);
                continue;
            }
            Err(error) => return Err(error),
        };
        if hit == Hit::Surface {
            return Ok(Some((path, element)));
        }
        if hit == Hit::PopupItem && popup.is_none() {
            popup = parent.map(|holder: Rc<(String, T)>| (holder.0.clone(), holder.1.clone()));
        }
        let expand_children = expansion.opens(children.len());
        let holder = (!children.is_empty()).then(|| Rc::new((path.clone(), element.clone())));
        pending.extend(children.into_iter().enumerate().map(|(index, child)| {
            (
                format!("{path}/children/{index}"),
                child,
                expand_children,
                holder.clone(),
            )
        }));
    }
    match (popup, incomplete) {
        (_, Some(error)) => Err(error),
        (found, None) => Ok(found),
    }
}

/// Whether a surface search stopped at its node budget, which means a surface
/// may still sit below the cut rather than being absent.
pub(crate) fn is_surface_search_limit(error: &AdapterError) -> bool {
    error
        .details
        .as_ref()
        .is_some_and(|details| details["kind"] == "surface_search_limit")
}

pub(super) fn surface_limit_error() -> AdapterError {
    AdapterError::new(
        ErrorCode::AppUnresponsive,
        "Accessibility surface search exceeded its node budget",
    )
    .with_details(serde_json::json!({
        "kind": "surface_search_limit",
        "limit": MAX_SURFACE_NODES,
        "complete": false,
        "retryable": false,
    }))
    .with_suggestion("Retry with the target application in a more stable UI state")
}

const MAX_ANCESTORS: usize = 64;
const MENU_PARTS: [&str; 7] = [
    "AXMenu",
    "AXMenuBar",
    "AXMenuBarItem",
    "AXMenuItem",
    "AXMenuButton",
    "AXPopUpButton",
    "AXComboBox",
];

#[derive(Default)]
pub(super) struct Link {
    pub(super) role: Option<String>,
    pub(super) subrole: Option<String>,
    pub(super) visible: Option<bool>,
}

/// A menu item sits in a popup drawn without a menu container when its parent
/// is not itself a menu or a control that owns one (a closed pop-up button
/// lists its items) and no link in the parent chain is hidden or a landmark
/// region. A list of menu items inside a landmark is page content.
/// `parent_chain` starts at the item's parent and runs upward.
pub(super) fn holds_popup(parent_chain: &[Link]) -> bool {
    let Some(parent) = parent_chain.first() else {
        return false;
    };
    let in_menu = parent
        .role
        .as_deref()
        .is_some_and(|role| MENU_PARTS.contains(&role));
    let landmark = |link: &Link| {
        link.subrole
            .as_deref()
            .is_some_and(|subrole| subrole.starts_with("AXLandmark"))
    };
    !in_menu
        && parent_chain
            .iter()
            .all(|link| link.visible != Some(false) && !landmark(link))
}

struct PopupCache<K> {
    settled: bool,
    last: Option<(K, bool)>,
}

fn judge_item<K>(
    cache: &mut PopupCache<K>,
    item_visible: Option<bool>,
    read_parent: impl FnOnce() -> Result<Option<K>, AdapterError>,
    same: impl Fn(&K, &K) -> bool,
    parent_chain: impl FnOnce(&K) -> Result<Vec<Link>, AdapterError>,
) -> Result<bool, AdapterError> {
    if cache.settled || item_visible == Some(false) {
        return Ok(false);
    }
    let Some(parent) = read_parent()? else {
        return Ok(false);
    };
    if let Some((cached, verdict)) = cache.last.as_ref()
        && same(cached, &parent)
    {
        return Ok(*verdict);
    }
    let verdict = holds_popup(&parent_chain(&parent)?);
    cache.last = Some((parent, verdict));
    cache.settled = verdict;
    Ok(verdict)
}

pub(super) struct PopupJudge {
    deadline: Deadline,
    cache: PopupCache<AXElement>,
}

impl PopupJudge {
    pub(super) fn new(deadline: Deadline) -> Self {
        Self {
            deadline,
            cache: PopupCache {
                settled: false,
                last: None,
            },
        }
    }

    pub(super) fn item_is_popup(&mut self, item: &AXElement) -> Result<bool, AdapterError> {
        let deadline = self.deadline;
        let visible = if self.cache.settled {
            None
        } else {
            surface_read::boolean(item, "AXVisible", deadline)?
        };
        judge_item(
            &mut self.cache,
            visible,
            || surface_read::element(item, "AXParent", deadline),
            same_element,
            |parent| ancestry(parent, deadline),
        )
    }
}

fn ancestry(element: &AXElement, deadline: Deadline) -> Result<Vec<Link>, AdapterError> {
    let mut chain = Vec::new();
    let mut current = Some(element.clone());
    while let Some(element) = current.take() {
        if chain.len() >= MAX_ANCESTORS {
            break;
        }
        chain.push(Link {
            role: surface_read::string(&element, "AXRole", deadline)?,
            subrole: surface_read::string(&element, "AXSubrole", deadline)?,
            visible: surface_read::boolean(&element, "AXVisible", deadline)?,
        });
        current = surface_read::element(&element, "AXParent", deadline)?;
    }
    Ok(chain)
}

#[cfg(test)]
#[path = "surface_search_tests.rs"]
mod tests;
