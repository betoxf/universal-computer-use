//! Finds the item a collection select should act on, starting from the
//! element whose name or text matched.

use agent_desktop_core::{AdapterError, ErrorCode};

/// A match on text alone, with no row or selectable ancestor, falls back to the
/// collection's own child that holds the text, so a list of plain groups still
/// selects.
pub(super) fn collection_owner<T: Clone>(
    element: &T,
    root: &T,
    named: bool,
    mut read: impl FnMut(&T) -> Result<(Option<String>, Option<T>), AdapterError>,
    same: impl Fn(&T, &T) -> bool,
) -> Result<Option<T>, AdapterError> {
    let mut selectable = None;
    let mut row = None;
    let mut item = None;
    let mut current = element.clone();
    for _ in 0..8 {
        if same(&current, root) {
            return Ok(row
                .or(selectable)
                .or(item.filter(|item| !named && !same(item, element))));
        }
        let (role, parent) = read(&current)?;
        if parent.as_ref().is_some_and(|parent| same(parent, root)) {
            item = Some(current.clone());
        }
        if row.is_none() && role.as_deref() == Some("AXRow") {
            row = Some(current.clone());
        }
        if role.as_deref().is_some_and(|role| {
            super::container_select::role_activates_by_selection(
                crate::tree::roles::ax_role_to_str(role),
            )
        }) {
            selectable.get_or_insert_with(|| current.clone());
        } else if named
            && selectable.is_none()
            && same(&current, element)
            && !matches!(
                role.as_deref(),
                Some("AXTextField" | "AXTextArea" | "AXSecureTextField")
            )
        {
            selectable = Some(current.clone());
        }
        let Some(parent) = parent else {
            return Err(incomplete("owner_parent_missing"));
        };
        current = parent;
    }
    Err(incomplete("owner_depth_limit"))
}

pub(super) fn incomplete(phase: &str) -> AdapterError {
    AdapterError::new(
        ErrorCode::AppUnresponsive,
        "Selection candidate evidence was incomplete",
    )
    .with_details(
        serde_json::json!({ "kind": "selection_evidence", "phase": phase, "complete": false }),
    )
    .with_disposition(agent_desktop_core::DeliverySemantics::not_delivered())
}
