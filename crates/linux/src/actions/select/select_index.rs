use agent_desktop_core::{
    ActionResult, AdapterError, Deadline, DeliveryObservation, DeliverySemantics, ErrorCode,
};

use super::select_open::{after_opened, open_combo_of};
use super::select_popup::Hit;
use super::select_route::{Pointer, already_satisfied, by_pointer_result, read_verification};
use crate::actions::call::Target;
use crate::actions::click::POLL_STEP;
use crate::actions::select::SELECT_SETTLE;
use crate::actions::write::mutation::{Fault, WriteKind, WriteReply, fault_of};
use crate::actions::write::write_call::{Call, invoke};
use crate::system::{ACCESSIBLE_INTERFACE, within};
use crate::tree::interfaces::TABLE_INTERFACE;
use crate::tree::properties::toolkit_trust::{ToolkitKind, is_gecko, kind};
use crate::tree::vocabulary::role_numbers::TABLE_CELL;
use crate::tree::vocabulary::states::TRANSIENT;
use crate::tree::{AtspiElement, list_children};

pub(in crate::actions) const UNPROVEN_INDEX_KIND: &str = "selection_index_unproven";

fn supports_indices(toolkit: &crate::tree::properties::toolkit_id::ToolkitId) -> bool {
    match kind(toolkit) {
        ToolkitKind::Gtk4 => false,
        ToolkitKind::Other => is_gecko(toolkit),
        _ => true,
    }
}

impl Target<'_> {
    /// Whether the container is a table: the children of a table are its
    /// cells, and its `Selection` indexes them as the `Table` interface does,
    /// so the index of a cell in its parent is the index `SelectChild` takes.
    fn indexes_cells(&self) -> bool {
        self.view()
            .ok()
            .and_then(|view| {
                view.interfaces()
                    .map(|names| names.iter().any(|name| name == TABLE_INTERFACE))
            })
            .unwrap_or(false)
    }

    fn native_child_exists(&self, index: i32) -> Result<bool, AdapterError> {
        let connection = self.bus.get(self.deadline)?;
        let element = self.element;
        within(self.deadline, async {
            let reply = connection
                .inner()
                .call_method(
                    Some(element.bus_name()),
                    element.path(),
                    Some(crate::tree::interfaces::SELECTION_INTERFACE),
                    "IsChildSelected",
                    &(index,),
                )
                .await;
            match reply {
                Ok(_) => Ok(true),
                Err(error) if fault_of(&error) == Fault::InvalidArgs => Ok(false),
                Err(error) => Err(crate::system::classify(&error)),
            }
        })
    }
}

impl Target<'_> {
    fn select_child(&self, index: i32) -> Result<WriteReply, AdapterError> {
        invoke(
            self,
            Call {
                interface: crate::tree::interfaces::SELECTION_INTERFACE,
                method: "SelectChild",
                body: &(index,),
                kind: WriteKind::SelectChild,
            },
        )
    }

    fn names_item(&self, item: &AtspiElement, child: &(String, String)) -> bool {
        child_names_item(child, item, || {
            crate::tree::capabilities::action_read::read_node_view(
                self.bus,
                &crate::actions::select::handle_of(item),
                self.deadline,
            )
            .is_ok_and(|view| {
                view.role() == Some(TABLE_CELL) && view.state(TRANSIENT) == Some(true)
            })
        })
    }

    fn accessible_indices(&self) -> bool {
        let toolkit = crate::tree::live_read::live_offscreen::toolkit_of(
            self.bus,
            self.element,
            self.deadline,
        );
        supports_indices(&toolkit) || self.indexes_cells()
    }

    fn counted_indices(&self) -> Result<bool, AdapterError> {
        let connection = self.bus.get(self.deadline)?;
        let element = self.element;
        let presented = within(self.deadline, async {
            list_children(connection.inner(), element).await
        })?
        .len();
        match i32::try_from(presented) {
            Ok(count) if count > 0 => {
                Ok(self.native_child_exists(count - 1)? && !self.native_child_exists(count)?)
            }
            _ => Ok(false),
        }
    }

    fn index(&self, item: &AtspiElement) -> Result<i32, AdapterError> {
        let connection = self.bus.get(self.deadline)?;
        within(self.deadline, async {
            let reply = connection
                .inner()
                .call_method(
                    Some(item.bus_name()),
                    item.path(),
                    Some(ACCESSIBLE_INTERFACE),
                    "GetIndexInParent",
                    &(),
                )
                .await
                .map_err(|error| crate::system::classify(&error))?;
            reply
                .body()
                .deserialize()
                .map_err(|error| AdapterError::internal(error.to_string()))
        })
    }

    fn child(&self, index: i32) -> Result<(String, String), AdapterError> {
        let connection = self.bus.get(self.deadline)?;
        within(self.deadline, async {
            let reply = connection
                .inner()
                .call_method(
                    Some(self.element.bus_name()),
                    self.element.path(),
                    Some(ACCESSIBLE_INTERFACE),
                    "GetChildAtIndex",
                    &(index,),
                )
                .await
                .map_err(|error| crate::system::classify(&error))?;
            let (bus, path): (String, zbus::zvariant::OwnedObjectPath) = reply
                .body()
                .deserialize()
                .map_err(|error| AdapterError::internal(error.to_string()))?;
            Ok((bus, path.to_string()))
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IndexProof {
    Toolkit,
    ToolkitOrCount,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Gate {
    Proceed,
    NeedCount,
    Refuse,
}

pub(crate) fn gate(proof: IndexProof, accessible: bool, counted: Option<bool>) -> Gate {
    match (proof, accessible, counted) {
        (_, true, _) => Gate::Proceed,
        (IndexProof::Toolkit, false, _) => Gate::Refuse,
        (IndexProof::ToolkitOrCount, false, None) => Gate::NeedCount,
        (IndexProof::ToolkitOrCount, false, Some(true)) => Gate::Proceed,
        (IndexProof::ToolkitOrCount, false, Some(false)) => Gate::Refuse,
    }
}

pub(crate) fn child_names_item(
    child: &(String, String),
    item: &AtspiElement,
    transient_cell: impl FnOnce() -> bool,
) -> bool {
    (child.0 == item.bus_name() && child.1 == item.path()) || transient_cell()
}

pub(crate) fn write(target: &Target<'_>, item: &AtspiElement) -> Result<WriteReply, AdapterError> {
    target.select_child(resolve(target, item)?)
}

pub(crate) fn unproven() -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionNotSupported,
        "The container's selection indices cannot be mapped to accessible rows safely",
    )
    .with_suggestion(format!(
        "A headless select cannot establish a safe index mapping, so refreshing or retrying it does not help. {} The result is checked against the row's selected state.",
        agent_desktop_core::headed_mode_suggestion("moves the pointer to click the row on X11")
    ))
    .with_details(serde_json::json!({ "kind": UNPROVEN_INDEX_KIND, "retryable": false }))
    .with_disposition(DeliverySemantics::not_delivered())
}

/// The index of `item` for a write that also clears the selection: only a
/// proof the toolkit itself gives is enough.
pub(crate) fn resolve(target: &Target<'_>, item: &AtspiElement) -> Result<i32, AdapterError> {
    resolve_with(target, item, IndexProof::Toolkit)
}

/// The index of `item` in the list of an open popup, whose commit is checked
/// against the value the control shows afterwards. On GTK 4 the accessible
/// children of a list view are the item widgets it presents, while
/// `SelectChild` indexes all of its item widgets, so the two index spaces are
/// the same exactly when no item widget goes unpresented. That holds when the
/// call about the last presented child is answered and the call about the
/// index past it is refused: the widget count is then the presented count.
/// The proof belongs to popup lists only. A general container can present a
/// header and hide a row, leaving both counts equal while every index past
/// the header names another item (probe L41-12), so a select on one needs the
/// toolkit's own index promise.
pub(crate) fn resolve_counted(
    target: &Target<'_>,
    item: &AtspiElement,
) -> Result<i32, AdapterError> {
    resolve_with(target, item, IndexProof::ToolkitOrCount)
}

pub(crate) fn write_counted(
    target: &Target<'_>,
    item: &AtspiElement,
) -> Result<WriteReply, AdapterError> {
    target.select_child(resolve_counted(target, item)?)
}

fn resolve_with(
    target: &Target<'_>,
    item: &AtspiElement,
    proof: IndexProof,
) -> Result<i32, AdapterError> {
    let accessible = target.accessible_indices();
    let counted = match gate(proof, accessible, None) {
        Gate::NeedCount => Some(target.counted_indices()?),
        _ => None,
    };
    if gate(proof, accessible, counted) == Gate::Refuse {
        return Err(unproven());
    }
    let index = target.index(item)?;
    let named = if index >= 0 {
        let child = target.child(index)?;
        Some(target.names_item(item, &child))
    } else {
        None
    };
    judge_index(index, named)
}

pub(crate) fn judge_index(index: i32, child_is_item: Option<bool>) -> Result<i32, AdapterError> {
    if child_is_item == Some(true) {
        return Ok(index);
    }
    Err(AdapterError::new(
        ErrorCode::StaleRef,
        "The selection index no longer names the intended row",
    )
    .with_disposition(DeliverySemantics::not_delivered()))
}

pub(in crate::actions) fn with_current_row<N: PartialEq, T>(
    observed: Result<N, AdapterError>,
    intended: &N,
    write: impl FnOnce() -> Result<T, AdapterError>,
) -> Result<T, AdapterError> {
    if observed.as_ref().ok() != Some(intended) {
        return Err(AdapterError::new(
            ErrorCode::StaleRef,
            "The selection index no longer identifies the intended row",
        )
        .with_suggestion("Refresh the snapshot before selecting the row again")
        .with_disposition(DeliverySemantics::not_delivered()));
    }
    write()
}

pub(in crate::actions) fn verification<N: PartialEq>(
    combo_value: Option<bool>,
    item_selected: Option<bool>,
    selected_row: Option<&N>,
    intended: &N,
) -> Option<bool> {
    if selected_row.is_some_and(|row| row != intended) {
        return Some(false);
    }
    combo_value.or_else(|| selected_row.map(|row| row == intended).or(item_selected))
}

/// Clicks `row` unless it is selected already, then waits for its `selected`
/// state: the click is delivered, and verified only by that state.
fn click_until_selected(
    row: &AtspiElement,
    pointer: &dyn Pointer,
    deadline: Deadline,
    mut read: impl FnMut() -> Option<bool>,
) -> Result<ActionResult, AdapterError> {
    if read() == Some(true) {
        return Ok(already_satisfied("select"));
    }
    let steps = pointer.click(row)?;
    let selected = deadline.poll_until(SELECT_SETTLE, POLL_STEP, read, |selected| {
        *selected == Some(true)
    });
    by_pointer_result(steps, DeliveryObservation::of_read(selected))
}

/// Selects a row of a list by clicking it. The row is the child of the list
/// that holds the match. A row of a collapsed combo is clicked after the
/// combo is opened by pointer and the row shows.
pub(in crate::actions) fn click_row(
    target: &Target<'_>,
    hit: &Hit<AtspiElement>,
    display_value: &str,
    pointer: &dyn Pointer,
) -> Result<ActionResult, AdapterError> {
    let row = hit.row.as_ref().unwrap_or(&hit.item);
    let read = || read_verification(target.bus, target, row, display_value, None);
    if read() == Some(true) {
        return Ok(already_satisfied("select"));
    }
    let opened = open_combo_of(target, row, pointer)?;
    after_opened(
        opened,
        click_until_selected(row, pointer, target.deadline, read),
    )
}

#[cfg(test)]
#[path = "select_index_tests.rs"]
mod select_index_tests;

#[cfg(test)]
#[path = "select_identity_tests.rs"]
mod select_identity_tests;

#[cfg(test)]
#[path = "select_row_tests.rs"]
mod select_row_tests;

#[cfg(test)]
#[path = "select_index_seam_tests.rs"]
mod select_index_seam_tests;
