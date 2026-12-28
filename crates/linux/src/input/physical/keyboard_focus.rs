use std::time::Duration;

use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, ErrorCode, InteractionPolicy};
use serde_json::json;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

use crate::actions::write::mutation::{Fault, fault_of};
use crate::input::deliver::ensure_budget;
use crate::input::physical::target_pointer::{ClickSpec, click_steps};
use crate::input::physical::target_world::LiveWorld;
use crate::system::{ACCESSIBLE_INTERFACE, PROPERTIES_INTERFACE, SharedBus, within};
use crate::tree::vocabulary::states::{EDITABLE, FOCUSED, READ_ONLY, StateBits};
use crate::tree::{AtspiElement, COMPONENT_INTERFACE, call};

pub(crate) fn refused() -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        "Keyboard focus on the target could not be proven; keyboard delivery was refused",
    )
    .with_details(json!({
        "check": "target_focus",
        "physical_delivery_started": false,
    }))
    .with_disposition(DeliverySemantics::not_delivered())
}

fn bus_error(error: zbus::Error) -> AdapterError {
    if fault_of(&error) == Fault::TimedOut {
        AdapterError::timeout("The target focus request did not answer in time")
            .with_platform_detail(error.to_string())
            .with_disposition(DeliverySemantics::not_delivered())
    } else {
        refused()
    }
}

/// The refusal of a `GrabFocus` whose reply never came: the target may have
/// taken the focus. No key was sent, so nothing is delivered, but the outcome
/// of the focus write is not known.
pub(in crate::input) fn reply_lost() -> AdapterError {
    AdapterError::timeout(
        "The target focus request did not answer; whether it took the focus is unknown",
    )
    .with_suggestion("Read the target's focus before retrying; no key was sent")
    .with_details(json!({
        "check": "target_focus",
        "focus_outcome": "uncertain",
        "physical_delivery_started": false,
    }))
    .with_disposition(DeliverySemantics::uncertain())
}

/// Whether preparing the keyboard sent a focus write to the target, and
/// whether that write was a pointer click.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Prepared {
    Untouched,
    FocusWritten,
    Clicked,
}

impl Prepared {
    /// A refusal after a focus write keeps that write in its report; after a
    /// sent click, physical delivery has started.
    pub(crate) fn account(self, error: AdapterError) -> AdapterError {
        match self {
            Self::Untouched => error,
            Self::FocusWritten => after_focus(error),
            Self::Clicked => after_click(after_focus(error)),
        }
    }
}

fn after_click(mut error: AdapterError) -> AdapterError {
    if let Some(map) = error
        .details
        .as_mut()
        .and_then(|details| details.as_object_mut())
    {
        map.insert("physical_delivery_started".to_owned(), json!(true));
    }
    error
}

/// A failure after an answered `GrabFocus`: the focus request went out, so the
/// focus may have moved and nothing here is `not_delivered`.
fn after_focus(mut error: AdapterError) -> AdapterError {
    let mut details = error.details.take().unwrap_or_else(|| json!({}));
    if let Some(map) = details.as_object_mut() {
        map.entry("focus_outcome").or_insert(json!("uncertain"));
    }
    let disposition = match error.disposition {
        DeliverySemantics::NotDelivered | DeliverySemantics::Unknown => {
            DeliverySemantics::delivered_unverified()
        }
        kept => kept,
    };
    error.with_details(details).with_disposition(disposition)
}

/// Sends `Component.GrabFocus` to `element`: `Ok(false)` when the toolkit
/// rejected the request, so nothing moved.
pub(crate) fn grab(
    bus: &SharedBus,
    element: &AtspiElement,
    deadline: Deadline,
) -> Result<bool, AdapterError> {
    let connection = bus.get(deadline)?;
    deadline.ensure_remaining()?;
    within(deadline, async {
        let reply = connection
            .inner()
            .call_method(
                Some(element.bus_name()),
                element.path(),
                Some(COMPONENT_INTERFACE),
                "GrabFocus",
                &(),
            )
            .await;
        grab_verdict(reply.err().map(|error| {
            let error_reply = matches!(error, zbus::Error::MethodError(..));
            (fault_of(&error), error_reply)
        }))
    })
    .map_err(|error| {
        if error.code == ErrorCode::Timeout && error.disposition != DeliverySemantics::uncertain() {
            reply_lost()
        } else {
            error
        }
    })
}

pub(crate) fn read(
    bus: &SharedBus,
    element: &AtspiElement,
    deadline: Deadline,
) -> Result<bool, AdapterError> {
    let connection = bus.get(deadline)?;
    within(deadline, focused(connection.inner(), element))
}

async fn focused(
    connection: &zbus::Connection,
    element: &AtspiElement,
) -> Result<bool, AdapterError> {
    let words = states(connection, element).await?;
    let bits = StateBits::new(&words);
    if bits.has(FOCUSED) {
        return Ok(true);
    }
    if !bits.has(EDITABLE) {
        return Ok(false);
    }
    match internal_editor_focused(connection, element).await {
        Err(error) if error.code != ErrorCode::Timeout => Ok(false),
        result => result,
    }
}

async fn states(
    connection: &zbus::Connection,
    element: &AtspiElement,
) -> Result<Vec<u32>, AdapterError> {
    call(connection, element, ACCESSIBLE_INTERFACE, "GetState", &())
        .await
        .map_err(bus_error)?
        .body()
        .deserialize()
        .map_err(|_| refused())
}

async fn parent(
    connection: &zbus::Connection,
    element: &AtspiElement,
) -> Result<AtspiElement, AdapterError> {
    let reply = call(
        connection,
        element,
        PROPERTIES_INTERFACE,
        "Get",
        &(ACCESSIBLE_INTERFACE, "Parent"),
    )
    .await
    .map_err(bus_error)?;
    let value: OwnedValue = reply.body().deserialize().map_err(|_| refused())?;
    let (bus, path) = <(String, OwnedObjectPath)>::try_from(value).map_err(|_| refused())?;
    Ok(AtspiElement::new(bus, path.to_string(), element.pid()))
}

async fn internal_editor_focused(
    connection: &zbus::Connection,
    element: &AtspiElement,
) -> Result<bool, AdapterError> {
    const PARENT_COORDINATES: u32 = 2;
    if !crate::tree::properties::interface_reads::supports(connection, element, COMPONENT_INTERFACE)
        .await
        .map_err(bus_error)?
    {
        return Ok(false);
    }
    let extents = call(
        connection,
        element,
        COMPONENT_INTERFACE,
        "GetExtents",
        &(PARENT_COORDINATES,),
    )
    .await
    .map_err(bus_error)?;
    let (x, y, width, height): (i32, i32, i32, i32) =
        extents.body().deserialize().map_err(|_| refused())?;
    if width <= 0 || height <= 0 {
        return Ok(false);
    }
    let x = x.checked_add(width / 2).ok_or_else(refused)?;
    let y = y.checked_add(height / 2).ok_or_else(refused)?;
    let hit = call(
        connection,
        element,
        COMPONENT_INTERFACE,
        "GetAccessibleAtPoint",
        &(x, y, PARENT_COORDINATES),
    )
    .await
    .map_err(bus_error)?;
    let (bus, path): (String, OwnedObjectPath) = hit.body().deserialize().map_err(|_| refused())?;
    let mut candidate = AtspiElement::new(bus, path.to_string(), element.pid());
    for _ in 0..2 {
        if candidate.bus_name() != element.bus_name() || candidate == *element {
            return Ok(false);
        }
        let owner = parent(connection, &candidate).await?;
        if owner == *element {
            let interfaces = call(
                connection,
                &candidate,
                ACCESSIBLE_INTERFACE,
                "GetInterfaces",
                &(),
            )
            .await
            .map_err(bus_error)?;
            let interfaces: Vec<String> = interfaces.body().deserialize().map_err(|_| refused())?;
            return Ok(interfaces
                .iter()
                .any(|i| i == "org.a11y.atspi.EditableText")
                && StateBits::new(&states(connection, &candidate).await?).has(FOCUSED));
        }
        candidate = owner;
    }
    Ok(false)
}

const SETTLE_READS: u32 = 10;
const SETTLE_POLL: Duration = Duration::from_millis(50);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Settle {
    Focused,
    PauseThenRead,
    Unproven,
}

pub(crate) fn settle_after(attempt: u32, focused: bool) -> Settle {
    if focused {
        Settle::Focused
    } else if attempt < SETTLE_READS {
        Settle::PauseThenRead
    } else {
        Settle::Unproven
    }
}

fn settle_focus(
    world: &LiveWorld<'_>,
    element: &AtspiElement,
    deadline: Deadline,
) -> Result<bool, AdapterError> {
    let mut attempt = 0;
    loop {
        ensure_budget(deadline)?;
        let focused = world.target_focused(element, deadline)?;
        match settle_after(attempt, focused) {
            Settle::Focused => return Ok(true),
            Settle::Unproven => return Ok(false),
            Settle::PauseThenRead => world.pause(SETTLE_POLL),
        }
        attempt += 1;
    }
}

pub(crate) fn is_editable(
    bus: &SharedBus,
    element: &AtspiElement,
    deadline: Deadline,
) -> Result<bool, AdapterError> {
    let connection = bus.get(deadline)?;
    let words = within(deadline, states(connection.inner(), element))?;
    let bits = StateBits::new(&words);
    Ok(bits.has(EDITABLE) && !bits.has(READ_ONLY))
}

/// Gives the keyboard to `element`: `Component.GrabFocus` first, and, when a
/// toolkit rejects it, one pointer click inside an editable field, which
/// places the caret and takes the focus a pointer takes. Only a live focused
/// read proves either; a click is never aimed at an element that is not an
/// editable field, because it would press it.
pub(crate) fn prepare(
    world: &LiveWorld<'_>,
    element: &AtspiElement,
    policy: InteractionPolicy,
    deadline: Deadline,
) -> Result<Prepared, AdapterError> {
    let mut plan = Preparation::default();
    let mut next = Next::ReadFocus;
    loop {
        let seen = match next {
            Next::ReadFocus => world.target_focused(element, deadline).map(Seen::Focused),
            Next::Grab => Ok(Seen::Grab(world.focus_target(element, deadline))),
            Next::Settle => settle_focus(world, element, deadline).map(Seen::Settled),
            Next::ReadEditable => world
                .pointer_can_focus(element, deadline)
                .map(Seen::Editable),
            Next::Click => Ok(Seen::Clicked(
                click_steps(world, element, ClickSpec::left(1, None), policy, deadline).map(drop),
            )),
            Next::Done(outcome) => return outcome,
        };
        next = match seen {
            Ok(seen) => plan.see(seen),
            Err(error) => plan.refuse(error),
        };
    }
}

#[path = "keyboard_focus_plan.rs"]
mod plan;
use plan::{Next, Preparation, Seen, grab_verdict};

#[cfg(test)]
#[path = "keyboard_focus_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "keyboard_focus_pointer_tests.rs"]
mod pointer_tests;
