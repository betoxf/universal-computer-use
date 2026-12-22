use agent_desktop_core::{
    AdapterError, Deadline, DeliveryObservation, DeliveryOutcome, DeliverySemantics, Effect,
    ErrorCode, InteractionPolicy,
};

use super::deliver::{deliver_candidate, deliver_collection_candidate};
use super::menu_open::{MenuOpenOutcome, menu_root};
use super::select_search::SelectSearch;
use crate::system::process::process_identity::ProcessIdentity;
use crate::tree::AXElement;

const MAX_SELECT_NODES: usize = 16_384;
const MAX_SELECT_DEPTH: u8 = 8;

pub(crate) fn select_from_menu(
    element: &AXElement,
    value: &str,
    policy: InteractionPolicy,
    deadline: Deadline,
) -> Result<bool, AdapterError> {
    crate::actions::background_effect::require_shown(
        policy,
        Effect::FocusSteal,
        "select",
        "shows_menu",
    )?;
    let pid = require_pid(element, deadline)?;
    let identity = require_identity(pid)?;
    let needs_opening = needs_opening(
        crate::actions::owned_menu::owned_menu_open(element, deadline) == Some(true),
        || Ok(crate::tree::surfaces::menu_element_for_pid(pid, deadline)?.is_some()),
    )?;
    let exposes_value = crate::tree::copy_value_typed(element, deadline).is_some();
    if needs_opening {
        match super::menu_open::open_menu(element, pid, deadline)? {
            MenuOpenOutcome::Opened => {}
            MenuOpenOutcome::NotDelivered => {
                return Err(AdapterError::new(
                    ErrorCode::ActionNotSupported,
                    "The target did not open a menu with AXPress, AXShowMenu or AXOpen",
                )
                .with_disposition(DeliverySemantics::not_delivered())
                .with_suggestion("Use click to open the control, then snapshot the menu."));
            }
            MenuOpenOutcome::DeliveredWithoutMenu => {
                return Err(AdapterError::new(
                    ErrorCode::ActionFailed,
                    "The control's menu action was delivered but no menu appeared",
                )
                .with_disposition(DeliverySemantics::delivered_unverified())
                .with_suggestion("Use click to open the control, then snapshot the menu."));
            }
        }
    }
    let result = select_open_menu_item(element, pid, identity, value, deadline);
    match result {
        Ok(_) if exposes_value => {
            verify_selected_value(element, value, deadline).map_err(after_menu_delivery)
        }
        Ok(verified) => Ok(verified),
        Err(error) => {
            super::menu_open::dismiss_open_menu(element, pid);
            Err(failed_selection(needs_opening, error))
        }
    }
}

/// Opening the menu is already a delivery. A missing item means nothing was
/// pressed; any other error keeps the disposition its own mutation reported.
fn failed_selection(opened_menu: bool, error: AdapterError) -> AdapterError {
    if opened_menu {
        return error.with_disposition(DeliverySemantics::delivered_unverified());
    }
    let item_not_found = error
        .details
        .as_ref()
        .and_then(|details| details.get("kind"))
        .and_then(serde_json::Value::as_str)
        == Some("select_menu_item_not_found");
    if item_not_found {
        error.with_disposition(DeliverySemantics::not_delivered())
    } else {
        error
    }
}

/// The control's own open menu is the one to choose from. A menu another
/// control opened is refused: a same-named item there would select wrongly.
fn needs_opening(
    own_menu_open: bool,
    any_menu_open: impl FnOnce() -> Result<bool, AdapterError>,
) -> Result<bool, AdapterError> {
    if own_menu_open {
        return Ok(false);
    }
    if any_menu_open()? {
        return Err(AdapterError::new(
            ErrorCode::ActionFailed,
            "Select refused to use a menu that another control opened",
        )
        .with_suggestion("Dismiss the open menu and retry select.")
        .with_disposition(DeliverySemantics::not_delivered()));
    }
    Ok(true)
}

fn verify_selected_value(
    element: &AXElement,
    expected: &str,
    deadline: Deadline,
) -> Result<bool, AdapterError> {
    let local_end = std::time::Instant::now() + std::time::Duration::from_millis(600);
    loop {
        prepare(element, deadline)?;
        if crate::tree::copy_value_typed(element, deadline)
            .as_deref()
            .is_some_and(|value| value.eq_ignore_ascii_case(expected))
        {
            return Ok(true);
        }
        if deadline.is_expired() {
            return Err(deadline.timeout_error().with_details(serde_json::json!({
                "kind": "select_value_not_observed",
                "complete": false,
            })));
        }
        if std::time::Instant::now() >= local_end {
            return Err(AdapterError::new(
                ErrorCode::ActionFailed,
                "The menu item was activated but the control value did not change",
            ));
        }
        let pause = deadline.remaining_slice(std::time::Duration::from_millis(25))?;
        std::thread::sleep(pause.min(std::time::Duration::from_millis(25)));
    }
}

fn after_menu_delivery(error: AdapterError) -> AdapterError {
    error.with_disposition(DeliverySemantics::delivered_unverified())
}

pub(crate) fn select_collection_item(
    element: &AXElement,
    value: &str,
    policy: InteractionPolicy,
    deadline: Deadline,
) -> Result<DeliveryOutcome, AdapterError> {
    let Some(candidate) =
        find_named_descendant(element, value, deadline, SelectSearch::Collection)?
    else {
        return Err(AdapterError::new(
            ErrorCode::ElementNotFound,
            format!(
                "No collection item matched the requested value ({} chars)",
                value.chars().count()
            ),
        )
        .with_suggestion("Use find to inspect the collection's available items.")
        .with_disposition(DeliverySemantics::not_delivered()));
    };
    select_collection_candidate(&candidate, policy, deadline)
}

fn select_open_menu_item(
    element: &AXElement,
    pid: i32,
    identity: ProcessIdentity,
    value: &str,
    deadline: Deadline,
) -> Result<bool, AdapterError> {
    loop {
        if !identity.still_matches()? {
            return Err(AdapterError::new(
                ErrorCode::AppUnresponsive,
                "The target process changed while selecting a menu item",
            ));
        }
        if let Some(menu) = menu_root(element, pid, deadline)?
            && let Some(candidate) =
                find_named_descendant(&menu, value, deadline, SelectSearch::MenuItem)?
        {
            return if activate_menu_item(&candidate, deadline)? {
                Ok(true)
            } else {
                wait_for_menu_to_close(element, pid, deadline)
            };
        }
        if deadline.is_expired() {
            return Err(deadline.timeout_error().with_details(serde_json::json!({
                "kind": "select_menu_item_not_found",
                "requested_chars": value.chars().count(),
                "complete": false,
            })));
        }
        let pause = deadline.remaining_slice(std::time::Duration::from_millis(25))?;
        std::thread::sleep(pause.min(std::time::Duration::from_millis(25)));
    }
}

fn find_named_descendant(
    root: &AXElement,
    value: &str,
    deadline: Deadline,
    search: SelectSearch,
) -> Result<Option<AXElement>, AdapterError> {
    let mut visited = 0_usize;
    scan_named_descendant(root, value, deadline, search, &mut visited)
        .map_err(|error| super::select_name::name_scan_deadline(error, visited, deadline))
}

fn scan_named_descendant(
    root: &AXElement,
    value: &str,
    deadline: Deadline,
    search: SelectSearch,
    visited: &mut usize,
) -> Result<Option<AXElement>, AdapterError> {
    let mut stack = vec![(root.clone(), 0_u8)];
    let mut selected: Option<AXElement> = None;
    while let Some((candidate, depth)) = stack.pop() {
        *visited = visited.saturating_add(1);
        if *visited > MAX_SELECT_NODES {
            return Err(AdapterError::new(
                ErrorCode::AppUnresponsive,
                "Select search exceeded its accessibility-node budget",
            )
            .with_details(serde_json::json!({
                "kind": "select_node_limit",
                "limit": MAX_SELECT_NODES,
                "complete": false,
            })));
        }
        let instant = deadline;
        match search {
            SelectSearch::Collection => {
                if let Some(target) =
                    super::select_name::collection_target(&candidate, root, value, instant)?
                {
                    if selected.as_ref().is_some_and(|previous| {
                        !crate::tree::properties::capabilities::same_element(previous, &target)
                    }) {
                        return Err(AdapterError::ambiguous_target(
                            "More than one collection item matched the requested value",
                        )
                        .with_disposition(DeliverySemantics::not_delivered()));
                    }
                    selected = Some(target);
                }
            }
            SelectSearch::MenuItem => {
                if super::select_name::matches(&candidate, value, instant)? {
                    return Ok(Some(candidate));
                }
            }
        }
        let children = boundary_children(depth, search, || {
            crate::tree::surface_read::elements(&candidate, "AXChildren", instant)
        })?;
        stack.extend(
            children
                .into_iter()
                .rev()
                .map(|child| (child, depth.saturating_add(1))),
        );
    }
    Ok(selected)
}

fn boundary_children(
    depth: u8,
    search: SelectSearch,
    read: impl FnOnce() -> Result<Vec<AXElement>, AdapterError>,
) -> Result<Vec<AXElement>, AdapterError> {
    if depth < MAX_SELECT_DEPTH {
        return read();
    }
    if matches!(search, SelectSearch::MenuItem) {
        return Ok(Vec::new());
    }
    if read()?.is_empty() {
        return Ok(Vec::new());
    }
    Err(AdapterError::new(
        ErrorCode::AppUnresponsive,
        "Collection selection search exceeded its depth budget",
    )
    .with_disposition(DeliverySemantics::not_delivered()))
}

fn activate_menu_item(candidate: &AXElement, deadline: Deadline) -> Result<bool, AdapterError> {
    deliver_candidate(
        false,
        || Ok(DeliveryOutcome::NotDelivered),
        || press_candidate(candidate, deadline),
    )
    .map(|outcome| outcome == DeliveryOutcome::Delivered(DeliveryObservation::Verified))
}

fn select_collection_candidate(
    candidate: &AXElement,
    policy: InteractionPolicy,
    deadline: Deadline,
) -> Result<DeliveryOutcome, AdapterError> {
    deliver_collection_candidate(
        policy,
        || super::container_select::select_within_container(candidate, deadline),
        || crate::actions::background_effect::press_fallback_effect(candidate, policy, deadline),
        || press_candidate(candidate, deadline),
    )
}

fn press_candidate(candidate: &AXElement, deadline: Deadline) -> Result<bool, AdapterError> {
    prepare(candidate, deadline)?;
    crate::actions::ax_helpers::try_ax_action_or_err(candidate, "AXPress", deadline)
}

fn wait_for_menu_to_close(
    element: &AXElement,
    pid: i32,
    deadline: Deadline,
) -> Result<bool, AdapterError> {
    menu_closed_after_press(
        || Ok(menu_root(element, pid, deadline)?.is_some()),
        deadline,
    )
}

/// The item was already pressed, so a failed menu read leaves the press unverified.
fn menu_closed_after_press(
    mut menu_open: impl FnMut() -> Result<bool, AdapterError>,
    deadline: Deadline,
) -> Result<bool, AdapterError> {
    let local_end = std::time::Instant::now() + std::time::Duration::from_millis(600);
    loop {
        match menu_open() {
            Ok(false) => return Ok(true),
            Ok(true) => {}
            Err(_) => return Ok(false),
        }
        if deadline.is_expired() || std::time::Instant::now() >= local_end {
            return Ok(false);
        }
        let pause = deadline.remaining_slice(std::time::Duration::from_millis(25))?;
        std::thread::sleep(pause.min(std::time::Duration::from_millis(25)));
    }
}

fn require_pid(element: &AXElement, deadline: Deadline) -> Result<i32, AdapterError> {
    crate::system::app::app_ops::pid_from_element(element, deadline).ok_or_else(|| {
        AdapterError::new(
            ErrorCode::AppUnresponsive,
            "Could not determine the target process for menu selection",
        )
    })
}

fn require_identity(pid: i32) -> Result<ProcessIdentity, AdapterError> {
    ProcessIdentity::capture(pid)?.ok_or_else(|| {
        AdapterError::new(
            ErrorCode::AppUnresponsive,
            "The target process exited before menu selection",
        )
    })
}

pub(super) fn prepare(element: &AXElement, deadline: Deadline) -> Result<(), AdapterError> {
    crate::tree::properties::attributes::set_messaging_timeout(element, deadline)
}

#[cfg(test)]
#[path = "select_menu_tests.rs"]
mod tests;
