use agent_desktop_core::{
    AdapterError, AppInfo, Deadline, DeliverySemantics, ErrorCode, LaunchArrival, LaunchFacts,
    LaunchGuidance, WindowInfo, system::launch_options::LaunchOptions,
    system::launch_result::LaunchResult,
};
use std::time::Duration;

use super::launch_plan::{
    LaunchArguments, LaunchPlan, looks_like_bundle_id, plan, requires_bundle_id_match,
    validate_app_identifier,
};
use super::launch_window::exact_window;
use super::launch_workspace::{WorkspaceTarget, has_installed_bundle_id, holds_bundle_id};

const MAX_ARGUMENT_COUNT: usize = 256;
const MAX_ENVIRONMENT_COUNT: usize = 256;
const MAX_LAUNCH_TEXT_BYTES: usize = 1024 * 1024;

enum LaunchTarget {
    Existing { pid: i32, process_instance: String },
    Forwarded { pid: i32, process_instance: String },
    New { baseline_instances: Vec<String> },
}

#[cfg(target_os = "macos")]
pub(crate) fn launch_app_impl(
    id: &str,
    options: &LaunchOptions,
    parent_deadline: Deadline,
) -> Result<LaunchResult, AdapterError> {
    validate_app_identifier(id).map_err(before_launch)?;
    validate_launch_options(options).map_err(before_launch)?;
    let deadline = if options.timeout_ms == 0 {
        parent_deadline
    } else {
        parent_deadline.capped(Duration::from_millis(options.timeout_ms))
    };
    ensure_launch_budget(deadline, id).map_err(before_launch)?;
    let arguments = LaunchArguments::classify(&options.args);
    let has_documents = !arguments.documents.is_empty();
    let initial = matching_apps(id, has_documents, deadline).map_err(before_launch)?;
    let launch_plan = plan(initial.len(), options, &arguments);
    match launch_plan {
        LaunchPlan::RefuseRunning => {
            return Err(agent_desktop_core::launch_already_running(
                id,
                &initial.iter().map(|app| app.pid).collect::<Vec<_>>(),
            ));
        }
        LaunchPlan::RefuseProcessInputs => {
            return Err(inputs_cannot_reach(id, &arguments, options));
        }
        LaunchPlan::Ambiguous => return Err(before_launch(ambiguous_apps(&initial))),
        LaunchPlan::Attach => {
            let app = initial[0].clone();
            let instance = required_instance(&app).map_err(before_launch)?;
            let pid = super::process::process_identity::to_pid_t(app.pid).map_err(before_launch)?;
            let window = exact_window(pid, &instance, deadline).map_err(before_launch)?;
            return Ok(result_from_app(&app, window.report()));
        }
        LaunchPlan::Fresh | LaunchPlan::Activate | LaunchPlan::Forward => {}
    }
    let (target, workspace_target) =
        launch_target(launch_plan, initial, id).map_err(before_launch)?;
    let launched = crate::system::launch_workspace::open(
        id,
        options,
        &arguments,
        workspace_target.as_ref(),
        deadline,
    )?;
    validate_launched_target(&target, &launched).map_err(|error| {
        super::launch_workspace::after_dispatch(workspace_target.as_ref(), error)
    })?;
    let window = super::launch_settled::settled_window(launched.0, &launched.1, options, deadline)
        .map_err(after_launch)?;
    let mut facts = target_facts(&target);
    if let LaunchTarget::Existing {
        pid,
        process_instance,
    } = &target
    {
        facts.postcondition_observed =
            super::launch_frontmost::frontmost_is(*pid, process_instance, deadline);
    }
    result_from_launched(&launched, window, id, facts).map_err(after_launch)
}

#[cfg(target_os = "macos")]
pub(super) fn launch_target_gone(pid: i32) -> AdapterError {
    AdapterError::new(
        ErrorCode::AppUnresponsive,
        "Launched application exited before it presented a window",
    )
    .with_details(serde_json::json!({ "pid": pid, "complete": false }))
    .with_suggestion("Check the application's own launch requirements, then retry.")
}

/// The attaching path reports the display name, so the launching path has to
/// report the same thing for the same field. A window already carries it; the
/// requested identifier is the fallback when there is no window to ask.
#[cfg(target_os = "macos")]
fn launched_display_name(window: Option<&WindowInfo>, id: &str) -> String {
    window
        .map(|window| window.app.clone())
        .unwrap_or_else(|| id.to_owned())
}

#[cfg(target_os = "macos")]
fn result_from_app(app: &AppInfo, window: Option<WindowInfo>) -> LaunchResult {
    let renderer = super::process::process_identity::to_pid_t(app.pid)
        .ok()
        .and_then(crate::system::renderer_kind::detect_chromium);
    LaunchResult {
        app: app.name.clone(),
        pid: app.pid,
        process_instance: app.process_instance.clone(),
        window,
        guidance: LaunchGuidance {
            renderer,
            ..LaunchGuidance::default()
        },
        disposition: LaunchArrival::Attached.facts().disposition(),
    }
}

#[cfg(target_os = "macos")]
pub(super) fn result_from_launched(
    launched: &(i32, String),
    window: Option<WindowInfo>,
    id: &str,
    facts: LaunchFacts,
) -> Result<LaunchResult, AdapterError> {
    let renderer = crate::system::renderer_kind::detect_chromium(launched.0);
    Ok(LaunchResult {
        app: launched_display_name(window.as_ref(), id),
        pid: agent_desktop_core::ProcessId::try_from(launched.0)
            .map_err(|_| AdapterError::internal("Launched process identifier is out of range"))?,
        process_instance: Some(launched.1.clone()),
        window,
        guidance: LaunchGuidance {
            renderer,
            ..LaunchGuidance::default()
        },
        disposition: facts.disposition(),
    })
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn launch_app_impl(
    _id: &str,
    _options: &LaunchOptions,
    _deadline: Deadline,
) -> Result<LaunchResult, AdapterError> {
    Err(AdapterError::not_supported("launch_app"))
}

#[cfg(target_os = "macos")]
fn launch_target(
    launch_plan: LaunchPlan,
    mut initial: Vec<AppInfo>,
    id: &str,
) -> Result<(LaunchTarget, Option<WorkspaceTarget>), AdapterError> {
    if !matches!(launch_plan, LaunchPlan::Activate | LaunchPlan::Forward) {
        return Ok((
            LaunchTarget::New {
                baseline_instances: initial
                    .iter()
                    .map(required_instance)
                    .collect::<Result<Vec<_>, _>>()?,
            },
            None,
        ));
    }
    let app = initial
        .pop()
        .ok_or_else(|| AdapterError::internal("An attach plan had no running application"))?;
    let process_instance = required_instance(&app)?;
    let pid = super::process::process_identity::to_pid_t(app.pid)?;
    let workspace = WorkspaceTarget::for_instance(pid, &process_instance, id, &app);
    let target = if launch_plan == LaunchPlan::Forward {
        LaunchTarget::Forwarded {
            pid,
            process_instance,
        }
    } else {
        LaunchTarget::Existing {
            pid,
            process_instance,
        }
    };
    Ok((target, Some(workspace)))
}

/// The refusal for plain arguments aimed at an instance that is already
/// running. Process arguments reach an application only as it starts, so
/// nothing is sent and the caller learns which arguments could not travel.
#[cfg(target_os = "macos")]
fn inputs_cannot_reach(
    id: &str,
    arguments: &LaunchArguments,
    options: &LaunchOptions,
) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        format!(
            "'{id}' is already running and its arguments and environment can only reach a new process"
        ),
    )
    .with_details(serde_json::json!({
        "arguments": arguments.plain,
        "environment": options.env.keys().collect::<Vec<_>>(),
    }))
    .with_suggestion(
        "Pass only paths of existing files to open them in the running instance, or close the running instance and launch again.",
    )
    .with_disposition(DeliverySemantics::not_delivered())
}

#[cfg(target_os = "macos")]
fn target_facts(target: &LaunchTarget) -> LaunchFacts {
    match target {
        LaunchTarget::Existing { .. } => LaunchFacts {
            attached: true,
            activation_dispatched: true,
            postcondition_observed: false,
        },
        LaunchTarget::Forwarded { .. } => LaunchArrival::Forwarded.facts(),
        LaunchTarget::New { .. } => LaunchArrival::Spawned.facts(),
    }
}

#[cfg(target_os = "macos")]
fn validate_launched_target(
    target: &LaunchTarget,
    launched: &(i32, String),
) -> Result<(), AdapterError> {
    match target {
        LaunchTarget::Existing {
            pid,
            process_instance,
        }
        | LaunchTarget::Forwarded {
            pid,
            process_instance,
        } => {
            if launched.0 == *pid && launched.1 == *process_instance {
                Ok(())
            } else {
                Err(AdapterError::new(
                    ErrorCode::AppUnresponsive,
                    "NSWorkspace returned an application other than the one the documents were addressed to",
                )
                .with_details(serde_json::json!({
                    "expected_pid": pid,
                    "returned_pid": launched.0,
                    "complete": false,
                })))
            }
        }
        LaunchTarget::New { baseline_instances } => {
            if baseline_instances.contains(&launched.1) {
                Err(AdapterError::new(
                    ErrorCode::AppUnresponsive,
                    "NSWorkspace reused an existing application during an exact fresh launch",
                )
                .with_details(serde_json::json!({
                    "returned_pid": launched.0,
                    "complete": false,
                })))
            } else {
                Ok(())
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn matching_apps(
    id: &str,
    has_documents: bool,
    deadline: Deadline,
) -> Result<Vec<AppInfo>, AdapterError> {
    ensure_launch_budget(deadline, id)?;
    let until = deadline;
    let installed = looks_like_bundle_id(id) && has_installed_bundle_id(id);
    crate::system::app::app_inventory::stabilize_apps_until(until, || {
        let inventory = super::app::workspace_apps::list_apps_scoped_until(id, None, until)?;
        let running = inventory.apps.iter().any(|app| holds_bundle_id(app, id));
        let pin = requires_bundle_id_match(id, has_documents, installed, running);
        let query = launch_query(id, pin);
        if inventory.apps.is_empty() {
            super::app::workspace_apps::require_complete_for(&inventory.skipped, query)?;
        }
        Ok(inventory
            .apps
            .into_iter()
            .filter(|app| query.admits(app))
            .collect())
    })
}

/// The inventory query a launch sends for `id`. When `id` is known to be a
/// bundle identifier it is also a requirement on the application's own bundle
/// identifier, so an application that merely calls itself `com.example.genuine`
/// cannot answer for that identifier and take the documents addressed to it.
/// A display name that merely contains a dot is not a bundle identifier, so it
/// still matches by name.
#[cfg(target_os = "macos")]
fn launch_query(id: &str, pin_bundle_id: bool) -> agent_desktop_core::AppInventoryQuery<'_> {
    agent_desktop_core::AppInventoryQuery::Exact {
        name: id,
        bundle_id: pin_bundle_id.then_some(id),
    }
}

#[cfg(target_os = "macos")]
pub(super) fn required_instance(app: &AppInfo) -> Result<String, AdapterError> {
    app.process_instance.clone().ok_or_else(|| {
        AdapterError::new(
            ErrorCode::AppUnresponsive,
            "Running application has no exact process instance token",
        )
        .with_details(serde_json::json!({ "pid": app.pid, "complete": false }))
    })
}

#[cfg(target_os = "macos")]
fn ambiguous_apps(apps: &[AppInfo]) -> AdapterError {
    AdapterError::ambiguous_process_target(
        "More than one application instance matches the launch target",
        &apps.iter().map(|app| app.pid).collect::<Vec<_>>(),
    )
}

#[cfg(target_os = "macos")]
fn ensure_launch_budget(deadline: Deadline, id: &str) -> Result<(), AdapterError> {
    if deadline.is_expired() {
        return Err(deadline
            .timeout_error()
            .with_details(serde_json::json!({ "app_name": id })));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub(super) fn before_launch(error: AdapterError) -> AdapterError {
    error.with_disposition(DeliverySemantics::not_delivered())
}

#[cfg(target_os = "macos")]
fn validate_launch_options(options: &LaunchOptions) -> Result<(), AdapterError> {
    if options.cwd.is_some() {
        return Err(AdapterError::new(
            ErrorCode::ActionNotSupported,
            "macOS Launch Services does not support an exact launch working directory",
        )
        .with_suggestion("Remove --cwd, or start the app through a dedicated launcher script"));
    }
    if options.args.len() > MAX_ARGUMENT_COUNT || options.env.len() > MAX_ENVIRONMENT_COUNT {
        return Err(AdapterError::new(
            ErrorCode::InvalidArgs,
            "Launch argument or environment entry count exceeds the supported limit",
        ));
    }
    let text_bytes = options
        .args
        .iter()
        .map(String::len)
        .chain(
            options
                .env
                .iter()
                .map(|(key, value)| key.len() + value.len()),
        )
        .try_fold(0_usize, usize::checked_add)
        .ok_or_else(|| AdapterError::new(ErrorCode::InvalidArgs, "Launch options are too large"))?;
    if text_bytes > MAX_LAUNCH_TEXT_BYTES {
        return Err(AdapterError::new(
            ErrorCode::InvalidArgs,
            "Launch argument and environment data exceeds one MiB",
        ));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub(super) fn after_launch(error: AdapterError) -> AdapterError {
    error.with_disposition(DeliverySemantics::delivered_unverified())
}

#[cfg(test)]
#[path = "launch_tests.rs"]
mod tests;
