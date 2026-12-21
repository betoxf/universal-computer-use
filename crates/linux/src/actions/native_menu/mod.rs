//! L41-17: activate process-bound GTK exports outside the nested AT-SPI dispatcher.

use std::collections::HashMap;

use agent_desktop_core::{
    Action, ActionResult, AdapterError, ChainRung, DeliveryObservation, DeliveryOutcome,
    DeliverySemantics, ErrorCode, StepMechanism,
};
use futures_util::future::join_all;
use serde_json::json;
use zbus::proxy::MethodFlags;
use zbus::zvariant::{OwnedValue, Signature};

use super::call::Target;
use super::call::judge_owner;
use crate::actions::call::run_semantic_chain;
use crate::system::bus::session_bus::SessionBus;
use crate::system::window::surface_read::read_surface;
use crate::system::x11::popups;
use crate::system::{ACCESSIBLE_INTERFACE, PROPERTIES_INTERFACE, owner_process_id, within};
use crate::tree::capabilities::action_read::NodeView;
use crate::tree::vocabulary::role_numbers::is_menu_item;
use crate::tree::{AtspiElement, call};

fn refuse(message: &str) -> AdapterError {
    super::click::refusal(
        ErrorCode::ActionFailed,
        message,
        json!({ "native_menu": "unresolved" }),
    )
}

fn session_refusal(error: AdapterError) -> AdapterError {
    match error.code {
        ErrorCode::Timeout => error,
        _ => {
            refuse("The exported menu action could not be read").with_platform_detail(error.message)
        }
    }
}

fn read_error(error: zbus::Error) -> AdapterError {
    refuse("The exported menu action could not be read").with_platform_detail(error.to_string())
}

async fn name(
    connection: &zbus::Connection,
    element: &AtspiElement,
) -> Result<String, AdapterError> {
    let reply = call(
        connection,
        element,
        PROPERTIES_INTERFACE,
        "Get",
        &(ACCESSIBLE_INTERFACE, "Name"),
    )
    .await
    .map_err(read_error)?;
    let value: OwnedValue = reply.body().deserialize().map_err(read_error)?;
    let text =
        <&str>::try_from(&value).map_err(|_| refuse("A menu ancestor's name could not be read"))?;
    Ok(text.to_owned())
}

pub(super) fn try_click(
    target: &Target<'_>,
    view: &NodeView,
) -> Result<Option<ActionResult>, AdapterError> {
    if !view.role().is_some_and(is_menu_item) {
        return Ok(None);
    }
    let frame = target
        .element
        .menu_owner()
        .or_else(|| target.element.frame().cloned());
    let Some(frame) = frame else { return Ok(None) };
    let accessibility = target.bus.get(target.deadline)?;
    let deadline = target.deadline;
    let caps = target.caps;
    let Some((_, state)) = read_surface(target.bus, caps, &frame, None, deadline)? else {
        return Ok(None);
    };
    let Some(client) = state.unique_client() else {
        return Ok(None);
    };
    let Some(export) =
        popups::read_menu_export(caps, client, target.element.pid(), target.deadline)
    else {
        return Ok(None);
    };
    let session = SessionBus::get(target.deadline).map_err(session_refusal)?;
    within(target.deadline, async {
        judge_owner(
            target.element.pid(),
            owner_process_id(&session, &export.bus_name)
                .await
                .map_err(Some),
        )
    })?;
    let labels = within(target.deadline, async {
        join_all(
            target
                .element
                .ancestry()
                .menu_ancestors()
                .iter()
                .map(|ancestor| name(accessibility.inner(), ancestor)),
        )
        .await
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
    })?;
    let mut labels = labels;
    if labels.iter().any(String::is_empty) {
        return Ok(None);
    }
    let Some(label) = view.name().filter(|name| !name.is_empty()) else {
        return Ok(None);
    };
    labels.push(label.to_owned());
    let Some(resolved) = within(target.deadline, async {
        native_menu_model::resolve(&session, &export.bus_name, &export.menubar_path, &labels)
            .await
            .map_err(read_error)
    })?
    else {
        return Ok(None);
    };
    let (action, path) = if let Some(action) = resolved.name.strip_prefix("win.") {
        (action, export.window_path.as_str())
    } else if let Some(action) = resolved.name.strip_prefix("app.") {
        (action, export.application_path.as_str())
    } else {
        return Ok(None);
    };
    let proxy = within(target.deadline, async {
        zbus::Proxy::new(&session, export.bus_name.as_str(), path, "org.gtk.Actions")
            .await
            .map_err(read_error)
    })?;
    let ((enabled, parameter, _),): ((bool, Signature, Vec<OwnedValue>),) =
        within(target.deadline, async {
            proxy.call("Describe", &(action,)).await.map_err(read_error)
        })?;
    let signature_matches = match resolved.target.as_ref() {
        Some(value) => value.value_signature() == &parameter,
        None => parameter.to_string().is_empty(),
    };
    if !enabled || !signature_matches || action.is_empty() {
        return Err(refuse(
            "The exported menu action is disabled or its parameter does not match",
        ));
    }
    let current_name = within(target.deadline, name(accessibility.inner(), target.element))?;
    if current_name != label {
        return Err(refuse("The menu target's name changed before activation"));
    }
    let parameters: Vec<OwnedValue> = resolved.target.into_iter().collect();
    let platform = HashMap::<String, OwnedValue>::new();
    let mut rungs = [ChainRung {
        label: "org.gtk.Actions.Activate",
        effects: &[],
        mechanism: StepMechanism::SemanticApi,
        run: Box::new(|| {
            within(target.deadline, async {
                proxy
                    .call_with_flags::<_, _, ()>(
                        "Activate",
                        MethodFlags::NoReplyExpected | MethodFlags::NoAutoStart,
                        &(action, &parameters, &platform),
                    )
                    .await
                    .map_err(read_error)?;
                Ok(DeliveryOutcome::Delivered(DeliveryObservation::Unread))
            })
            .map_err(|error| error.with_disposition(DeliverySemantics::delivered_unverified()))
        }),
    }];
    run_semantic_chain(
        &Action::Click,
        &mut rungs,
        target.deadline,
        "Refresh the snapshot to inspect the action's result before retrying.",
    )
    .map(Some)
}

pub(crate) mod native_menu_model;

#[cfg(test)]
#[path = "native_menu_tests.rs"]
mod tests;
