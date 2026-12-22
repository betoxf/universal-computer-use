use crate::{
    AdapterError, AppError, AppInfo, Deadline, ErrorCode, WindowInfo,
    adapter::{PlatformAdapter, WindowFilter},
    system::{
        app_lookup::{exact_apps, process_identity, resolve_app},
        process_state::ProcessState,
        window_lookup::find_window_for_process,
    },
};
use serde_json::json;

const PROCESS_STATE_PROBE_BUDGET: std::time::Duration = std::time::Duration::from_secs(1);

/// The one window a command targets, found the same way for every command that
/// takes `--window-id` and `--app`, so they agree with `list-windows`. A window
/// id is exact identity and is looked up first; an app name only narrows it.
/// Without an id the app decides, and without either the focused app does.
pub(crate) fn resolve_scoped_window(
    window_id: Option<&str>,
    app: Option<&str>,
    adapter: &dyn PlatformAdapter,
    deadline: Deadline,
) -> Result<WindowInfo, AppError> {
    match window_id {
        Some(window_id) => resolve_exact_id(window_id, app, adapter, deadline),
        None => resolve_owned(app, adapter, deadline),
    }
}

fn resolve_owned(
    app: Option<&str>,
    adapter: &dyn PlatformAdapter,
    deadline: Deadline,
) -> Result<WindowInfo, AppError> {
    let owner = resolve_app(app, adapter, deadline)?;
    find_window_for_process(
        process_identity(&owner)?,
        Some(&owner.name),
        adapter,
        deadline,
    )
}

fn resolve_exact_id(
    window_id: &str,
    app: Option<&str>,
    adapter: &dyn PlatformAdapter,
    deadline: Deadline,
) -> Result<WindowInfo, AppError> {
    let owners = app
        .map(|name| named_owners(name, adapter, deadline))
        .transpose()?;
    let filter = WindowFilter {
        focused_only: false,
        app: app.map(str::to_string),
    };
    let mut candidates = adapter
        .list_windows(&filter, deadline)?
        .into_iter()
        .filter(|window| window.id == window_id)
        .collect::<Vec<_>>();
    if candidates.is_empty() {
        candidates = exact_surface_candidates(window_id, owners.as_deref(), adapter, deadline)?;
    }
    if let Some(owners) = owners.as_deref() {
        candidates.retain(|window| {
            owners.iter().any(|owner| {
                window.pid == owner.pid && window.process_instance == owner.process_instance
            })
        });
    }
    match candidates.len() {
        0 => Err(missing_window_error(
            window_id,
            owners.as_deref(),
            adapter,
            deadline,
        )),
        1 => Ok(candidates.swap_remove(0)),
        _ => Err(AdapterError::ambiguous_target(format!(
            "Multiple windows matched id '{window_id}'"
        ))
        .with_suggestion("Run 'list-windows' to see the matching windows, then retry with --app.")
        .with_details(json!({ "candidate_count": candidates.len() }))
        .into()),
    }
}

fn named_owners(
    name: &str,
    adapter: &dyn PlatformAdapter,
    deadline: Deadline,
) -> Result<Vec<AppInfo>, AppError> {
    let owners = exact_apps(adapter, name, None, deadline)?;
    if owners.is_empty() {
        return Err(AdapterError::new(
            ErrorCode::AppNotFound,
            format!("Application '{name}' was not found with exact process identity"),
        )
        .with_suggestion("Application name as reported by list-apps")
        .unsent()
        .into());
    }
    for owner in &owners {
        process_identity(owner)?;
    }
    Ok(owners)
}

fn missing_window_error(
    window_id: &str,
    owners: Option<&[AppInfo]>,
    adapter: &dyn PlatformAdapter,
    deadline: Deadline,
) -> AppError {
    let stopped = owners.and_then(|owners| {
        owners.iter().find(|owner| {
            let Ok(process) = process_identity(owner) else {
                return false;
            };
            let probe = deadline.capped(PROCESS_STATE_PROBE_BUDGET);
            adapter.process_state(process, probe).ok() == Some(ProcessState::Unresponsive)
        })
    });
    if let Some(owner) = stopped {
        return AdapterError::app_unresponsive(&owner.name).into();
    }
    AdapterError::new(
        ErrorCode::WindowNotFound,
        format!("Window '{window_id}' was not found"),
    )
    .with_suggestion(
        "Run 'list-windows' or 'list-surfaces' to refresh window and surface IDs, then retry.",
    )
    .unsent()
    .into()
}

const SURFACE_WINDOW_KINDS: [crate::SnapshotSurface; 3] = [
    crate::SnapshotSurface::Alert,
    crate::SnapshotSurface::Sheet,
    crate::SnapshotSurface::Popover,
];

fn exact_surface_candidates(
    window_id: &str,
    owners: Option<&[AppInfo]>,
    adapter: &dyn PlatformAdapter,
    deadline: Deadline,
) -> Result<Vec<WindowInfo>, AppError> {
    let Some(owners) = owners else {
        return Ok(adapter
            .window_by_id(window_id, deadline)?
            .filter(|window| window.id == window_id)
            .into_iter()
            .collect());
    };
    let mut matched = Vec::new();
    for owner in owners {
        let process = process_identity(owner)?;
        for surface in SURFACE_WINDOW_KINDS {
            match adapter.recorded_surface_window(process.clone(), window_id, surface, deadline) {
                Ok(Some(mut window)) => {
                    window.app = owner.name.clone();
                    matched.push(window);
                    break;
                }
                Ok(None) => {}
                Err(error) if error.code == ErrorCode::WindowNotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    Ok(matched)
}

#[cfg(test)]
#[path = "scoped_window_tests.rs"]
mod tests;
