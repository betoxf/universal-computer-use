use agent_desktop_core::{
    ActionResult, AdapterError, Deadline, DeliveryObservation, DeliveryOutcome, DeliverySemantics,
    ErrorCode,
};
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

use super::select_popup::{Container, Hit, ItemReader};
use super::select_route::read_verification;
use super::{BusReader, handle_of, parent_of, select_through};
use crate::actions::call::Target;
use crate::actions::click::refusal;
use crate::actions::toggle_state::{Flag, drive_to};
use crate::actions::write::mutation::{WriteKind, WriteReply};
use crate::actions::write::write_call::{Call, invoke};
use crate::system::{PROPERTIES_INTERFACE, SharedBus, within};
use crate::tree::AtspiElement;
use crate::tree::capabilities::action_read::{NodeView, read_node_view};
use crate::tree::element::child_view::child_at_own_index;
use crate::tree::interfaces::SELECTION_INTERFACE;
use crate::tree::vocabulary::role_numbers::TABLE_CELL;
use crate::tree::vocabulary::states::TRANSIENT;

pub(super) fn deliver(
    toggle: bool,
    selected: Option<bool>,
    count: impl FnOnce() -> Option<Option<i32>>,
    invoke: impl FnOnce() -> Result<WriteReply, AdapterError>,
    observe: impl FnOnce() -> Result<Option<bool>, AdapterError>,
) -> Result<DeliveryOutcome, AdapterError> {
    if toggle && selected == Some(true) {
        match count() {
            Some(Some(count)) if count > 1 => return Ok(DeliveryOutcome::NotDelivered),
            None | Some(Some(1)) => {}
            _ => {
                return Err(refusal(
                    ErrorCode::ActionFailed,
                    "The container's exclusive selection could not be confirmed before the action",
                    serde_json::json!({ "selection": "unread" }),
                ));
            }
        }
    }
    let outcome = if toggle {
        drive_to(true, Flag::of(selected), invoke, || Flag::Unknown)?
    } else {
        match invoke()? {
            WriteReply::Absent => DeliveryOutcome::NotDelivered,
            WriteReply::Done => DeliveryOutcome::Delivered(DeliveryObservation::Unread),
        }
    };
    match outcome {
        DeliveryOutcome::Delivered(_) => Ok(DeliveryOutcome::observed(observe()?)),
        DeliveryOutcome::Satisfied => match observe()? {
            Some(true) => Ok(DeliveryOutcome::Satisfied),
            _ => Err(refusal(
                ErrorCode::ActionFailed,
                "The requested selection was not observed before the action",
                serde_json::json!({ "selection": "unconfirmed" }),
            )),
        },
        other => Ok(other),
    }
}

pub(super) fn keep_only_the_item(
    target: &Target<'_>,
    holder: &Target<'_>,
    item: &AtspiElement,
    display_value: &str,
) -> Result<Option<bool>, AdapterError> {
    let count = selected_count(holder);
    if !needs_replacement(count) {
        return Ok(exclusive_verdict(count));
    }
    replace_with_only(holder, item).map_err(|error| {
        if error.disposition == DeliverySemantics::not_delivered() {
            error.with_disposition(DeliverySemantics::delivered_unverified())
        } else {
            error
        }
    })?;
    let reread = read_verification(target.bus, target, item, display_value, Some(holder));
    Ok(match reread {
        Some(true) => exclusive_verdict(selected_count(holder)),
        other => other,
    })
}

/// Whether `parent` has `node` at the index `node` reports in its parent:
/// one `GetIndexInParent` and one `GetChildAtIndex`, so a parent that
/// reports millions of children is never listed.
fn is_child_at_own_index(
    bus: &SharedBus,
    parent: &AtspiElement,
    node: &AtspiElement,
    deadline: Deadline,
) -> Result<bool, AdapterError> {
    let connection = bus.get(deadline)?;
    let transient = read_node_view(bus, &handle_of(node), deadline)
        .is_ok_and(|view| view.state(TRANSIENT) == Some(true));
    within(deadline, async {
        Ok(child_at_own_index(connection.inner(), parent, node)
            .await?
            .is_some_and(|(bus, path)| {
                (bus == node.bus_name() && path == node.path()) || transient
            }))
    })
}

pub(super) fn selection_parent(
    reader: &mut BusReader<'_>,
    node: &AtspiElement,
) -> Result<Option<Container<AtspiElement>>, AdapterError> {
    let Some(parent) = parent_of(reader.bus, node, reader.deadline)? else {
        return Ok(None);
    };
    if !reader.inspect(&parent)?.selection {
        return Ok(None);
    }
    let is_cell = read_node_view(reader.bus, &handle_of(node), reader.deadline)
        .is_ok_and(|view| view.role() == Some(TABLE_CELL));
    let present = if is_cell {
        is_child_at_own_index(reader.bus, &parent, node, reader.deadline)?
    } else {
        reader
            .children(&parent)?
            .0
            .iter()
            .any(|sibling| sibling.same_object(node))
    };
    Ok(present.then_some(Container { node: parent }))
}

/// The last rung of a click on a node that names no action of its own: the
/// parent that advertises `Selection` selects it. `None` when the node has
/// no such parent, so the click stays refused. The result is the selection
/// of the node, checked by its `selected` state, and, as for a select, no
/// other child of the parent stays selected.
pub(crate) fn select_by_parent(
    target: &Target<'_>,
    view: &NodeView,
) -> Result<Option<ActionResult>, AdapterError> {
    let mut reader = BusReader::of(target);
    let Some(container) = selection_parent(&mut reader, target.element)? else {
        return Ok(None);
    };
    let hit = Hit {
        item: target.element.clone(),
        container: Some(container.clone()),
        row: None,
        own: false,
    };
    let display_value = view.name().unwrap_or_default().to_owned();
    select_through(target, &hit, Some(&container), &display_value).map(Some)
}

pub(in crate::actions) fn selected_count(holder: &Target<'_>) -> Option<i32> {
    let connection = holder.bus.get(holder.deadline).ok()?;
    let element = holder.element;
    within(holder.deadline, async {
        let reply = connection
            .inner()
            .call_method(
                Some(element.bus_name()),
                element.path(),
                Some(PROPERTIES_INTERFACE),
                "Get",
                &(SELECTION_INTERFACE, "NSelectedChildren"),
            )
            .await;
        Ok(reply.ok().and_then(|message| {
            let value = message.body().deserialize::<OwnedValue>().ok()?;
            i32::try_from(value).ok()
        }))
    })
    .ok()
    .flatten()
}

fn read_child(
    holder: &Target<'_>,
    interface: &str,
    method: &str,
    index: i32,
) -> Result<AtspiElement, AdapterError> {
    let connection = holder.bus.get(holder.deadline)?;
    let element = holder.element;
    within(holder.deadline, async {
        let reply = connection
            .inner()
            .call_method(
                Some(element.bus_name()),
                element.path(),
                Some(interface),
                method,
                &(index,),
            )
            .await
            .map_err(|error| AdapterError::internal(error.to_string()))?;
        let (name, path) = reply
            .body()
            .deserialize::<(String, OwnedObjectPath)>()
            .map_err(|error| AdapterError::internal(error.to_string()))?;
        Ok(AtspiElement::new(name, path.to_string(), element.pid()))
    })
}

pub(in crate::actions) fn selected_child(holder: &Target<'_>) -> Option<AtspiElement> {
    if selected_count(holder) != Some(1) {
        return None;
    }
    read_child(holder, SELECTION_INTERFACE, "GetSelectedChild", 0).ok()
}

pub(in crate::actions) fn needs_replacement(count: Option<i32>) -> bool {
    count.is_some_and(|count| count > 1)
}

pub(in crate::actions) fn exclusive_verdict(count: Option<i32>) -> Option<bool> {
    match count {
        Some(1) => Some(true),
        _ => None,
    }
}

pub(in crate::actions) fn replace_with_only(
    holder: &Target<'_>,
    item: &crate::tree::AtspiElement,
) -> Result<(), AdapterError> {
    super::select_index::resolve(holder, item)?;
    let cleared = invoke(
        holder,
        Call {
            interface: SELECTION_INTERFACE,
            method: "ClearSelection",
            body: &(),
            kind: WriteKind::ClearSelection,
        },
    )? == WriteReply::Done;
    if !cleared {
        return Err(replacement_refused());
    }
    match super::select_index::write(holder, item)
        .map_err(|error| error.with_disposition(DeliverySemantics::uncertain()))?
    {
        WriteReply::Done => Ok(()),
        WriteReply::Absent => Err(replacement_refused()),
    }
}

fn replacement_refused() -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        "The container did not replace its selection with only the requested item",
    )
    .with_disposition(DeliverySemantics::delivered_unverified())
}

#[cfg(test)]
#[path = "select_verb_tests.rs"]
mod select_verb_tests;

#[cfg(test)]
#[path = "select_exclusive_tests.rs"]
mod select_exclusive_tests;
