use super::{
    AXElement,
    properties::element::element_for_pid,
    surface_read,
    surface_search::{ChildExpansion, Hit, PopupJudge, find_surface_descendant_with},
};
use agent_desktop_core::{AdapterError, Deadline, ErrorCode, SnapshotSurface};
use std::collections::VecDeque;

pub(crate) fn observe<T>(
    identity: crate::system::process::process_identity::ProcessIdentity,
    deadline: Deadline,
    mut operation: impl FnMut() -> Result<T, AdapterError>,
) -> Result<T, AdapterError> {
    surface_read::ensure_before_deadline(deadline)?;
    let mut reacquired = false;
    agent_desktop_core::refs::resolve_retry::retry_incomplete_until(deadline, || {
        reacquire_once(deadline, &mut reacquired, || {
            require_generation(identity)?;
            let result = operation();
            require_generation(identity)?;
            result
        })
    })
}

pub(crate) fn require_generation(
    identity: crate::system::process::process_identity::ProcessIdentity,
) -> Result<(), AdapterError> {
    if identity.still_matches()? {
        Ok(())
    } else {
        Err(AdapterError::stale_ref_because(
            "Application process instance changed during observation",
        ))
    }
}

fn reacquire_once<T>(
    deadline: Deadline,
    reacquired: &mut bool,
    mut operation: impl FnMut() -> Result<T, AdapterError>,
) -> Result<T, AdapterError> {
    loop {
        surface_read::ensure_before_deadline(deadline)?;
        match operation() {
            Err(mut error) if invalidated(&error) => {
                if !*reacquired {
                    *reacquired = true;
                    continue;
                }
                error.code = ErrorCode::AppUnresponsive;
                let mut details = error
                    .details
                    .take()
                    .unwrap_or_else(|| serde_json::json!({}));
                if let Some(fields) = details.as_object_mut() {
                    fields.insert("complete".into(), false.into());
                    fields.insert("retryable".into(), false.into());
                    fields.insert("menu_root_reacquired".into(), true.into());
                }
                return Err(error.with_details(details));
            }
            result => return result,
        }
    }
}

pub(super) fn invalidated(error: &AdapterError) -> bool {
    error
        .details
        .as_ref()
        .and_then(|details| details["ax_error"].as_i64())
        == Some(i64::from(accessibility_sys::kAXErrorInvalidUIElement))
}

pub(crate) fn root_for_pid(
    pid: i32,
    surface: SnapshotSurface,
    deadline: Deadline,
) -> Result<Option<AXElement>, AdapterError> {
    match surface {
        SnapshotSurface::Menubar => menubar_for_pid(pid, deadline),
        SnapshotSurface::Menu => menu_element_for_pid(pid, deadline),
        _ => Err(AdapterError::not_supported("native menu surface")),
    }
}

pub(super) fn require_root<T>(
    read: Result<Option<T>, AdapterError>,
    surface: SnapshotSurface,
    message: &str,
) -> Result<T, AdapterError> {
    read?.ok_or_else(|| AdapterError::surface_absent(surface, message))
}

#[cfg(target_os = "macos")]
fn menubar_for_pid(pid: i32, deadline: Deadline) -> Result<Option<AXElement>, AdapterError> {
    let app = element_for_pid(pid);
    let Some(menubar) = surface_read::element(&app, "AXMenuBar", deadline)? else {
        return Ok(None);
    };
    if !has_role(&menubar, "AXMenuBar", deadline)? {
        return Err(invalid_root_error());
    }
    Ok(Some(menubar))
}

#[cfg(target_os = "macos")]
fn menu_element_for_pid(pid: i32, deadline: Deadline) -> Result<Option<AXElement>, AdapterError> {
    Ok(open_menus_for_pid(pid, deadline)?
        .into_iter()
        .next()
        .map(|(_, _, menu)| menu))
}

pub(crate) fn open_menus_for_pid(
    pid: i32,
    deadline: Deadline,
) -> Result<Vec<(&'static str, String, AXElement)>, AdapterError> {
    open_menus_for_pid_until(pid, Transient::Menu, deadline)
}

fn open_menus_for_pid_until(
    pid: i32,
    accept: Transient,
    deadline: Deadline,
) -> Result<Vec<(&'static str, String, AXElement)>, AdapterError> {
    let mut menus = Vec::new();
    let mut children =
        |element: &AXElement| surface_read::elements(element, "AXChildren", deadline);
    let mut selected = |element: &AXElement| {
        Ok(surface_read::boolean(element, "AXSelected", deadline)? == Some(true))
    };
    let mut is_menu = |element: &AXElement| displayed_menu(element, deadline);
    if let Some(menubar) = menubar_for_pid(pid, deadline)? {
        let mut items = Vec::new();
        for (index, child) in surface_read::elements(&menubar, "AXChildren", deadline)?
            .into_iter()
            .enumerate()
        {
            if has_role(&child, "AXMenuBarItem", deadline)? && selected(&child)? {
                items.push((format!("app/menubar/children/{index}"), child));
            }
        }
        let open = open_menubar_menus_with(items, &mut children, &mut |_| Ok(true), &mut is_menu)?;
        menus.extend(open.into_iter().map(|(id, menu)| ("menu", id, menu)));
    }
    if menus.is_empty()
        && let Some(extras) = crate::tree::shell_surface::extras_menu_bar(pid, deadline)?
    {
        let mut node = |element: &AXElement| {
            Ok(extras_bar_node(
                surface_read::string(element, "AXRole", deadline)?.as_deref(),
            ))
        };
        let items = status_items_with(&extras, "app/extras-menubar", &mut children, &mut node)?;
        let open = open_menubar_menus_with(items, &mut children, &mut selected, &mut is_menu)?;
        menus.extend(open.into_iter().map(|(id, menu)| ("menu", id, menu)));
    }
    if menus.is_empty()
        && let Some((id, menu)) = surface_from_app(pid, accept, deadline)?
    {
        menus.push(("context_menu", id, menu));
    }
    Ok(menus)
}

/// What a search below the application accepts as the open transient surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Transient {
    Menu,
    MenuOrPopover,
}

/// The menu or popover the application shows, in one pass: an open menu bar
/// menu first, then the bounded search below the application.
#[cfg(target_os = "macos")]
pub(crate) fn open_transient_surface(
    pid: i32,
    deadline: Deadline,
) -> Result<Option<AXElement>, AdapterError> {
    Ok(
        open_menus_for_pid_until(pid, Transient::MenuOrPopover, deadline)?
            .into_iter()
            .next()
            .map(|(_, _, surface)| surface),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuBarNode {
    Item,
    Wrapper,
    Other,
}

fn extras_bar_node(role: Option<&str>) -> MenuBarNode {
    if super::shell_surface::is_status_item_role(role) {
        MenuBarNode::Item
    } else if super::shell_surface::is_grouping_wrapper(role) {
        MenuBarNode::Wrapper
    } else {
        MenuBarNode::Other
    }
}

fn status_items_with<T>(
    bar: &T,
    prefix: &str,
    children: &mut impl FnMut(&T) -> Result<Vec<T>, AdapterError>,
    node: &mut impl FnMut(&T) -> Result<MenuBarNode, AdapterError>,
) -> Result<Vec<(String, T)>, AdapterError> {
    let mut pending = VecDeque::new();
    for (index, child) in children(bar)?.into_iter().enumerate() {
        pending.push_back((format!("{prefix}/children/{index}"), child, 0_usize));
    }
    let mut items = Vec::new();
    while let Some((path, element, depth)) = pending.pop_front() {
        match node(&element)? {
            MenuBarNode::Item => items.push((path, element)),
            MenuBarNode::Wrapper if depth < super::shell_surface::MAX_GROUP_DEPTH => {
                for (index, child) in children(&element)?.into_iter().enumerate() {
                    pending.push_back((format!("{path}/children/{index}"), child, depth + 1));
                }
            }
            MenuBarNode::Wrapper | MenuBarNode::Other => {}
        }
    }
    Ok(items)
}

fn open_menubar_menus_with<T>(
    items: Vec<(String, T)>,
    children: &mut impl FnMut(&T) -> Result<Vec<T>, AdapterError>,
    selected: &mut impl FnMut(&T) -> Result<bool, AdapterError>,
    is_menu: &mut impl FnMut(&T) -> Result<bool, AdapterError>,
) -> Result<Vec<(String, T)>, AdapterError> {
    let mut menus = Vec::new();
    for (item_path, item) in items {
        if !selected(&item)? {
            continue;
        }
        for (child_index, child) in children(&item)?.into_iter().enumerate() {
            if is_menu(&child)? {
                menus.push((format!("{item_path}/children/{child_index}"), child));
            }
        }
    }
    Ok(menus)
}

#[cfg(target_os = "macos")]
fn surface_from_app(
    pid: i32,
    accept: Transient,
    deadline: Deadline,
) -> Result<Option<(String, AXElement)>, AdapterError> {
    let app = element_for_pid(pid);
    for (index, menu) in surface_read::elements(&app, "AXMenus", deadline)?
        .into_iter()
        .enumerate()
    {
        if displayed_menu(&menu, deadline)? {
            return Ok(Some((format!("app/menus/{index}"), menu)));
        }
    }
    if let Some(focused) = surface_read::element(&app, "AXFocusedUIElement", deadline)?
        && let Some(menu) =
            find_menu_descendant(focused, "app/focused-element".into(), accept, deadline)?
    {
        return Ok(Some(menu));
    }
    for (index, child) in surface_read::elements(&app, "AXChildren", deadline)?
        .into_iter()
        .enumerate()
    {
        if let Some(menu) =
            find_menu_descendant(child, format!("app/children/{index}"), accept, deadline)?
        {
            return Ok(Some(menu));
        }
    }
    Ok(None)
}

#[cfg(target_os = "macos")]
pub(super) fn find_transient_surface(
    root: AXElement,
    source: String,
    deadline: Deadline,
) -> Result<Option<(String, AXElement)>, AdapterError> {
    find_menu_descendant(root, source, Transient::MenuOrPopover, deadline)
}

/// The menu an element opened directly below itself. Searching from the element
/// avoids application-tree walks that stop at a large content container above it.
pub(crate) fn menu_below_element(
    element: &AXElement,
    deadline: Deadline,
) -> Result<Option<AXElement>, AdapterError> {
    Ok(
        find_menu_descendant(element.clone(), "element".into(), Transient::Menu, deadline)?
            .map(|(_, menu)| menu),
    )
}

fn find_menu_descendant(
    root: AXElement,
    source: String,
    accept: Transient,
    deadline: Deadline,
) -> Result<Option<(String, AXElement)>, AdapterError> {
    let expansion = match accept {
        Transient::Menu => ChildExpansion::AnchorsOnly,
        Transient::MenuOrPopover => ChildExpansion::EveryNode,
    };
    let mut judge = PopupJudge::new(deadline);
    find_surface_descendant_with(root, source, expansion, deadline, |element, expand| {
        let role = surface_read::string(element, "AXRole", deadline)?;
        if role.as_deref() == Some("AXMenuBar") {
            return Ok((Hit::Other, Vec::new()));
        }
        if accept == Transient::MenuOrPopover
            && (role.as_deref() == Some("AXPopover")
                || surface_read::string(element, "AXSubrole", deadline)?.as_deref()
                    == Some("AXPopover"))
        {
            return Ok((Hit::Surface, Vec::new()));
        }
        if role.as_deref() == Some("AXMenu")
            && surface_read::boolean(element, "AXVisible", deadline)? != Some(false)
        {
            return Ok((Hit::Surface, Vec::new()));
        }
        let hit = if role.as_deref() == Some("AXMenuItem") && judge.item_is_popup(element)? {
            Hit::PopupItem
        } else {
            Hit::Other
        };
        if !expand {
            return Ok((hit, Vec::new()));
        }
        Ok((
            hit,
            surface_read::elements(element, "AXChildren", deadline)?,
        ))
    })
}

fn menu_visible(
    visible: Option<bool>,
    hidden: Option<bool>,
    bounds: Option<agent_desktop_core::Rect>,
) -> bool {
    visible != Some(false)
        && hidden != Some(true)
        && bounds.is_some_and(|bounds| bounds.width > 0.0 && bounds.height > 0.0)
}

#[cfg(target_os = "macos")]
fn displayed_menu(element: &AXElement, deadline: Deadline) -> Result<bool, AdapterError> {
    if !has_role(element, "AXMenu", deadline)? {
        return Ok(false);
    }
    let visible = surface_read::boolean(element, "AXVisible", deadline)?;
    let hidden = surface_read::boolean(element, "AXHidden", deadline)?;
    let bounds = crate::tree::element_bounds::read_bounds_with_deadline(element, deadline)?;
    Ok(menu_visible(visible, hidden, bounds))
}

#[cfg(target_os = "macos")]
fn has_role(element: &AXElement, expected: &str, deadline: Deadline) -> Result<bool, AdapterError> {
    Ok(surface_read::string(element, "AXRole", deadline)?.as_deref() == Some(expected))
}

fn invalid_root_error() -> AdapterError {
    AdapterError::new(
        ErrorCode::AppUnresponsive,
        "Application returned an invalid menu bar root",
    )
    .with_details(serde_json::json!({
        "kind": "surface_root_invalid", "surface": "menubar", "complete": false,
        "retryable": false,
    }))
}

#[cfg(test)]
#[path = "app_menu_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "app_menu_search_tests.rs"]
mod search_tests;
