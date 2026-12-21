use super::{TrayTarget, call, item, menu_event, menu_layout};
use agent_desktop_core::{
    Action, ActionRequest, ActionResult, ActionStep, AdapterError, Deadline, DeliverySemantics,
    ErrorCode, IdentifierKind, InteractionLease, NativeHandle, RefEntry, StepMechanism,
};
use zbus::Connection;

pub(crate) fn execute(
    target: &TrayTarget,
    request: ActionRequest,
    lease: &InteractionLease,
) -> Result<ActionResult, AdapterError> {
    let deadline = lease.deadline();
    let connection = call::session(deadline)?;
    call::require_owner(&connection, &target.owner, deadline)?;
    let evidence = item::read(&connection, target, deadline)?;
    if evidence.passive {
        return Err(
            AdapterError::new(ErrorCode::ActionFailed, "The tray item is hidden")
                .with_disposition(DeliverySemantics::not_delivered()),
        );
    }
    if target.entry_id.is_some() {
        if !matches!(request.action, Action::Click) {
            return Err(unsupported_action(
                target.label_path.last().map_or("", String::as_str),
                &request.action,
            ));
        }
        return menu_event::deliver(&connection, target, deadline);
    }
    let wire = BusWire {
        connection: &connection,
        target,
        deadline,
    };
    let item = Item {
        title: &evidence.title,
        methods: &evidence.methods,
        request: &request,
    };
    run(&item, &wire)
}

fn malformed() -> AdapterError {
    AdapterError::stale_ref_because("The ref's tray identity could not be read")
}

pub(super) fn target_of_entry(entry: &RefEntry) -> Result<TrayTarget, AdapterError> {
    entry
        .identity
        .native_id
        .as_ref()
        .filter(|id| id.kind == IdentifierKind::RuntimeId)
        .and_then(|id| decode(&id.value))
        .ok_or_else(malformed)
}

/// Re-identifies a stored tray ref against the live bus. The ref binds the
/// unique bus name, so an owner that left, or a restarted service under the
/// same well-known name, never reaches a process the snapshot did not see.
pub(crate) fn resolve(entry: &RefEntry, deadline: Deadline) -> Result<NativeHandle, AdapterError> {
    let target = target_of_entry(entry)?;
    let connection = call::session(deadline)?;
    call::require_owner(&connection, &target.owner, deadline)?;
    if let Some(menu) = target.menu_path.clone() {
        let layout = menu_layout::read(&connection, &target.owner, &menu, deadline)?;
        menu_layout::find(&layout, &target)?;
    }
    Ok(NativeHandle::new(target))
}

const PREFIX: &str = "tray:";

pub(super) fn is_tray_id(value: &str) -> bool {
    value.starts_with(PREFIX)
}

pub(super) fn encode(target: &TrayTarget) -> String {
    let value = serde_json::json!({
        "owner": target.owner,
        "object_path": target.object_path,
        "menu_path": target.menu_path,
        "entry_id": target.entry_id,
        "label_path": target.label_path,
    });
    format!("{PREFIX}{value}")
}

pub(super) fn decode(value: &str) -> Option<TrayTarget> {
    let body = value.strip_prefix(PREFIX)?;
    let target: TrayTarget = serde_json::from_str(body).ok()?;
    (!target.owner.is_empty()
        && target.object_path.starts_with('/')
        && target.menu_path.is_some() == target.entry_id.is_some()
        && target
            .menu_path
            .as_deref()
            .is_none_or(|path| path.starts_with('/'))
        && target.entry_id.is_none() == target.label_path.is_empty())
    .then_some(target)
}

pub(crate) fn refusal(title: &str, action: &Action) -> AdapterError {
    let (verb, method) = match action {
        Action::RightClick => ("right-click", "ContextMenu"),
        _ => ("click", "Activate"),
    };
    AdapterError::new(
        ErrorCode::ActionNotSupported,
        format!("The tray item '{title}' lists no {method} method, so {verb} cannot be delivered"),
    )
    .with_suggestion(
        "Use an advertised menu entry; a title match cannot establish a native pointer receiver",
    )
    .with_details(serde_json::json!({ "physical_delivery_started": false }))
    .with_disposition(DeliverySemantics::not_delivered())
}

pub(crate) fn unsupported_action(title: &str, action: &Action) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionNotSupported,
        format!(
            "The tray item '{title}' supports click and right-click, not {}",
            action.name()
        ),
    )
    .with_details(serde_json::json!({ "physical_delivery_started": false }))
    .with_disposition(DeliverySemantics::not_delivered())
}

/// What an item action needs from the bus, so its rules run on a recording
/// fake.
pub(crate) trait ItemWire {
    fn owner_present(&self) -> Result<bool, AdapterError>;
    fn send(&self, method: &str) -> Result<(), AdapterError>;
}

pub(crate) struct BusWire<'a> {
    pub(crate) connection: &'a Connection,
    pub(crate) target: &'a TrayTarget,
    pub(crate) deadline: Deadline,
}

impl ItemWire for BusWire<'_> {
    fn owner_present(&self) -> Result<bool, AdapterError> {
        call::owner_alive(self.connection, &self.target.owner, self.deadline)
    }

    fn send(&self, method: &str) -> Result<(), AdapterError> {
        call::call(
            self.connection,
            call::Endpoint {
                destination: &self.target.owner,
                path: &self.target.object_path,
                interface: item::ITEM_INTERFACE,
            },
            method,
            &(0i32, 0i32),
            self.deadline,
        )
        .map(|_| ())
    }
}

pub(crate) struct Item<'a> {
    pub(crate) title: &'a str,
    pub(crate) methods: &'a [String],
    pub(crate) request: &'a ActionRequest,
}

fn step(label: &'static str, mechanism: StepMechanism) -> ActionStep {
    ActionStep::succeeded(label).with_mechanism(mechanism)
}

pub(crate) fn run(item: &Item<'_>, wire: &dyn ItemWire) -> Result<ActionResult, AdapterError> {
    let action = &item.request.action;
    let method = match action {
        Action::Click => "Activate",
        Action::RightClick => "ContextMenu",
        _ => return Err(unsupported_action(item.title, action)),
    };
    if !item.methods.iter().any(|listed| listed == method) {
        return Err(refusal(item.title, action));
    }
    if !wire.owner_present()? {
        return Err(call::owner_gone());
    }
    wire.send(method)?;
    Ok(ActionResult::from_execution(
        action,
        vec![step("sni-method", StepMechanism::SemanticApi)],
    ))
}

#[cfg(test)]
#[path = "activate_tests.rs"]
mod activate_tests;
#[cfg(test)]
#[path = "identity_tests.rs"]
mod identity_tests;
