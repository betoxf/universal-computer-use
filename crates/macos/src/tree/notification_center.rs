use std::time::Duration;

use agent_desktop_core::{
    AdapterError, AppInfo, Deadline, DeliverySemantics, Effect, ErrorCode, InteractionPolicy,
    MouseButton, ProcessIdentity, SurfaceOpening, WindowInfo,
};

use crate::actions::ax_helpers;
use crate::actions::physical_click::{self, PhysicalClick};
use crate::system::process::process_identity;

use super::{AXElement, shell_surface, surface_read, surface_window};

/// The process that presents Notification Center.
const NOTIFICATION_CENTER_HOSTS: [&str; 1] = ["com.apple.notificationcenterui"];

/// The `AXIdentifier` of the OS clock status item that opens Notification
/// Center: a system status-item identity, not an app name, so it reads the same
/// in every system language.
const CLOCK_STATUS_ITEM_IDENTIFIER: &str = "com.apple.menuextra.clock";

const POLL: Duration = Duration::from_millis(50);

fn is_panel_role_subrole(role: Option<&str>, subrole: Option<&str>) -> bool {
    role == Some("AXWindow") && subrole == Some("AXSystemDialog")
}

/// Whether `element` is the Notification Center panel window, identified by its
/// `AXWindow` role and `AXSystemDialog` subrole.
pub(crate) fn is_panel_window(
    element: &AXElement,
    deadline: Deadline,
) -> Result<bool, AdapterError> {
    let role = surface_read::string(element, "AXRole", deadline)?;
    let subrole = surface_read::string(element, "AXSubrole", deadline)?;
    Ok(is_panel_role_subrole(role.as_deref(), subrole.as_deref()))
}

/// The first accessibility window of `pid` that is the Notification Center panel.
pub(crate) fn panel_window_for_pid(
    pid: i32,
    deadline: Deadline,
) -> Result<Option<AXElement>, AdapterError> {
    for window in surface_window::ax_windows_for_pid(pid, deadline)? {
        if is_panel_window(&window, deadline)? {
            return Ok(Some(window));
        }
    }
    Ok(None)
}

/// The running Notification Center process, looked up through the application
/// inventory rather than a `pgrep` subprocess.
pub(crate) fn running_app(deadline: Deadline) -> Result<Option<AppInfo>, AdapterError> {
    let inventory = crate::system::app::workspace_apps::list_apps_inventory_until(deadline)?;
    let app = inventory
        .apps
        .iter()
        .find(|app| {
            NOTIFICATION_CENTER_HOSTS
                .iter()
                .any(|host| app.bundle_id.as_deref() == Some(*host))
        })
        .cloned();
    if app.is_none() {
        crate::system::app::workspace_apps::require_complete(&inventory.skipped)?;
    }
    Ok(app)
}

/// The open Notification Center panel, verified as a visible window owned by the
/// current Notification Center process generation.
pub(crate) fn open_window(deadline: Deadline) -> Result<Option<WindowInfo>, AdapterError> {
    let Some(app) = running_app(deadline)? else {
        return Ok(None);
    };
    if app.process_instance.is_none() {
        return Err(panel_identity_error(None));
    }
    surface_window::visible_window_for_app(&app, deadline, |window| {
        is_panel_window(window, deadline)
    })
}

/// The Notification Center panel for a stored window, verified against the live
/// process generation and the panel role and subrole.
pub(crate) fn resolve_panel_element(
    window: &WindowInfo,
    deadline: Deadline,
) -> Result<AXElement, AdapterError> {
    let Some(app) = running_app(deadline)? else {
        return Err(panel_identity_error(Some(&window.id)));
    };
    if window.pid != app.pid || window.process_instance != app.process_instance {
        return Err(panel_identity_error(Some(&window.id)));
    }
    let element =
        crate::system::window::window_resolve::observation_window_element(window, deadline)?;
    if !is_panel_window(&element, deadline)? {
        return Err(panel_identity_error(Some(&window.id)));
    }
    Ok(element)
}

pub(crate) fn verify_panel_process(
    process: &ProcessIdentity,
    window_id: Option<&str>,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    match running_app(deadline)? {
        Some(app)
            if app.pid == process.pid
                && app.process_instance.as_deref() == Some(process.instance.as_str()) =>
        {
            Ok(())
        }
        _ => Err(panel_identity_error(window_id)),
    }
}

pub(crate) fn panel_identity_error(window_id: Option<&str>) -> AdapterError {
    let message = window_id.map_or_else(
        || "The process is not the Notification Center panel".to_string(),
        |window_id| format!("Window '{window_id}' is not the Notification Center panel"),
    );
    AdapterError::new(ErrorCode::WindowNotFound, message)
        .with_disposition(DeliverySemantics::not_delivered())
}

/// The Notification Center process id while its panel is open.
pub(crate) fn is_open(deadline: Deadline) -> Result<Option<i32>, AdapterError> {
    open_window(deadline)?
        .map(|window| process_identity::to_pid_t(window.pid))
        .transpose()
}

/// Presses the Clock status item, or clicks it by bounds when the menu bar
/// wraps it in a group. Pressing it presents the Notification Center panel, so
/// the policy must permit the foreground before anything is sent.
pub(crate) fn trigger_clock(
    policy: InteractionPolicy,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    crate::actions::background_effect::require(
        policy,
        Effect::FocusSteal,
        "open-system-surface",
        "shows_menu",
    )?;
    let Some((clock, placement)) =
        shell_surface::find_status_item(CLOCK_STATUS_ITEM_IDENTIFIER, deadline)?
    else {
        return Err(clock_failure(format!(
            "The clock status item ({CLOCK_STATUS_ITEM_IDENTIFIER}) is not in the menu bar extras"
        ))
        .with_suggestion(
            "The clock status item opens Notification Center; make sure it is visible in the menu bar, then retry",
        ));
    };
    if placement == shell_surface::StatusItemPlacement::Grouped {
        let click = PhysicalClick {
            button: MouseButton::Left,
            count: 1,
            verified_point: None,
        };
        return physical_click::click_via_bounds(&clock, click, policy, deadline);
    }
    if ax_helpers::try_ax_action_or_err(&clock, "AXPress", deadline)? {
        return Ok(());
    }
    Err(clock_failure(
        "The clock status item did not accept AXPress",
    ))
}

fn clock_failure(message: impl Into<String>) -> AdapterError {
    AdapterError::new(ErrorCode::ActionFailed, message)
        .with_disposition(DeliverySemantics::not_delivered())
}

/// Opens Notification Center and returns the panel it presents. A closed
/// center needs a headed policy, because opening it takes the foreground.
pub(crate) fn open_surface(
    policy: InteractionPolicy,
    deadline: Deadline,
) -> Result<SurfaceOpening, AdapterError> {
    if let Some(window) = open_window(deadline)? {
        return Ok(SurfaceOpening::Present(window));
    }
    if !policy.is_headed() {
        return Err(closed_center_policy_error(policy));
    }
    trigger_clock(policy, deadline)?;
    wait_until_open(deadline)
        .map(SurfaceOpening::Raised)
        .map_err(post_trigger_failure)
}

fn post_trigger_failure(error: AdapterError) -> AdapterError {
    error
        .with_disposition(DeliverySemantics::delivered_unverified())
        .with_suggestion(
            "The Clock status item was triggered; check 'snapshot --surface notification-center' or 'list-surfaces --app \"Notification Center\"' before retrying because triggering Clock again toggles Notification Center closed.",
        )
}

/// Polls until Notification Center presents its panel.
pub(crate) fn wait_until_open(deadline: Deadline) -> Result<WindowInfo, AdapterError> {
    loop {
        if let Some(window) = open_window(deadline)? {
            return Ok(window);
        }
        if deadline.is_expired() {
            return Err(AdapterError::timeout(
                "Notification Center did not open within the operation deadline",
            ));
        }
        std::thread::sleep(POLL.min(deadline.remaining()));
    }
}

pub(crate) fn closed_center_policy_error(policy: InteractionPolicy) -> AdapterError {
    AdapterError::policy_denied_for_policy(
        "Notification Center is closed and observation cannot open it in headless mode",
        policy,
    )
    .with_suggestion(format!(
        "You can open Notification Center yourself. {}",
        agent_desktop_core::headed_mode_suggestion(
            "opens Notification Center and changes desktop focus"
        )
    ))
}

#[cfg(test)]
#[path = "notification_center_tests.rs"]
mod tests;
