use agent_desktop_core::{AdapterError, RefEntry, SnapshotSurface};

use super::resolve_read_context::ResolveReadContext;
use crate::tree::application_windows::DuplicateWindows;
use crate::tree::application_windows::NumberedLookup;
use crate::tree::element_dedupe::push_unique;
use crate::tree::properties::element::element_for_pid;
use crate::tree::{AXElement, notification_center, shell_surface::extras_menu_bar};

#[cfg(target_os = "macos")]
pub(in crate::tree) fn candidate_roots(
    entry: &RefEntry,
    context: &mut ResolveReadContext,
) -> Result<Vec<AXElement>, AdapterError> {
    let deadline = context.deadline;
    crate::tree::locator_deadline::remaining(deadline)?;
    let pid = crate::system::process::process_identity::to_pid_t(entry.process.pid)?;
    let application = element_for_pid(pid);
    if entry.source.source_surface != SnapshotSurface::Window {
        super::resolve_source_app::verify_source_application(&application, entry, context)?;
        return source_surface_scoped_roots(&application, entry, context);
    }
    if source_window_scope_required(entry) && entry.source.source_window_id.is_some() {
        return source_window_scoped_roots(&application, entry, context, DuplicateWindows::KeepAll);
    }
    super::resolve_source_app::verify_source_application(&application, entry, context)?;
    if source_window_scope_required(entry) {
        return source_window_scoped_roots(&application, entry, context, DuplicateWindows::KeepAll);
    }
    if entry.source.is_process_rooted() {
        return Ok(vec![application]);
    }

    let mut roots = Vec::new();
    let mut windows = read_windows(&application, context)?;
    if windows.is_empty() {
        windows = crate::tree::application_windows::read_current(&application, &windows, deadline)?;
    }
    add_array(&mut roots, Some(windows));
    add_array(
        &mut roots,
        read_root_array(&application, "AXMenus", context)?,
    );
    add_array(
        &mut roots,
        read_root_array(&application, "AXChildren", context)?,
    );
    crate::tree::locator_deadline::remaining(deadline)?;
    Ok(roots)
}

#[cfg(target_os = "macos")]
fn source_surface_scoped_roots(
    application: &AXElement,
    entry: &RefEntry,
    context: &mut ResolveReadContext,
) -> Result<Vec<AXElement>, AdapterError> {
    let deadline = context.deadline;
    let pid = crate::system::process::process_identity::to_pid_t(entry.process.pid)?;
    let root = match entry.source.source_surface {
        SnapshotSurface::Sheet | SnapshotSurface::Popover | SnapshotSurface::Alert
            if entry.source.source_window_id.is_some() =>
        {
            let scoped = match source_window_scoped_roots(
                application,
                entry,
                context,
                DuplicateWindows::Reject,
            ) {
                Ok(scoped) => scoped,
                Err(error)
                    if error
                        .details
                        .as_ref()
                        .and_then(|details| details["kind"].as_str())
                        == Some("resolution_window_bridge_miss") =>
                {
                    let root = saved_surface_fallback(entry, |number| {
                        crate::tree::window_surface::surface_for_pid_with_window_number(
                            pid,
                            entry.source.source_surface,
                            Some(number),
                            deadline,
                        )
                    })?;
                    let root = surface_or_bridge_error(root, error)?;
                    return Ok(vec![root]);
                }
                Err(error) => return Err(error),
            };
            match scoped.into_iter().next() {
                Some(window) => crate::tree::surfaces::surface_in_window(
                    &window,
                    entry.source.source_surface,
                    deadline,
                )?,
                None => None,
            }
        }
        SnapshotSurface::Focused => crate::tree::surfaces::focused_surface_for_pid(pid, deadline)?,
        SnapshotSurface::Menu => {
            crate::tree::app_menu::root_for_pid(pid, SnapshotSurface::Menu, deadline)?
        }
        SnapshotSurface::Menubar => {
            crate::tree::app_menu::root_for_pid(pid, SnapshotSurface::Menubar, deadline)?
        }
        SnapshotSurface::Sheet => crate::tree::surfaces::sheet_for_pid(pid, deadline)?,
        SnapshotSurface::Popover => crate::tree::surfaces::popover_for_pid(pid, deadline)?,
        SnapshotSurface::Alert => crate::tree::surfaces::alert_for_pid(pid, deadline)?,
        SnapshotSurface::Dock => Some(application.clone()),
        SnapshotSurface::MenuBarExtras => extras_menu_bar(pid, deadline)?,
        SnapshotSurface::NotificationCenter => {
            let window_id = entry.source.source_window_id.as_deref();
            let Some(process) = entry.process.identity() else {
                return Err(notification_center::panel_identity_error(window_id));
            };
            notification_center::verify_panel_process(&process, window_id, deadline)?;
            let candidate = if window_id.is_some() {
                source_window_scoped_roots(application, entry, context, DuplicateWindows::Reject)?
                    .into_iter()
                    .next()
            } else {
                notification_center::panel_window_for_pid(pid, deadline)?
            };
            if let Some(window) = &candidate
                && !notification_center::is_panel_window(window, deadline)?
            {
                return Err(notification_center::panel_identity_error(window_id));
            }
            candidate
        }
        _ => None,
    };
    let Some(root) = root else {
        return Err(
            AdapterError::element_not_found("saved source surface").with_details(
                serde_json::json!({
                    "kind": "source_surface_absent",
                    "surface": entry.source.source_surface.as_str(),
                    "complete": true,
                    "retryable": true,
                }),
            ),
        );
    };
    Ok(vec![root])
}

#[cfg(target_os = "macos")]
fn source_window_scoped_roots(
    application: &AXElement,
    entry: &RefEntry,
    context: &mut ResolveReadContext,
    duplicates: DuplicateWindows,
) -> Result<Vec<AXElement>, AdapterError> {
    let deadline = context.deadline;
    if let Some(id) = entry.source.source_window_id.as_deref() {
        if source_window_number(entry).is_none() {
            return Err(
                AdapterError::element_not_found("saved source window").with_details(
                    serde_json::json!({
                        "kind": "source_window_identity_invalid",
                        "source_window_id": id,
                        "complete": true,
                        "retryable": false,
                    }),
                ),
            );
        }
        crate::system::window::window_resolve::verify_window_identity_until(
            id,
            crate::system::window::window_resolve::WindowIdentityEvidence {
                pid: crate::system::process::process_identity::to_pid_t(entry.process.pid)?,
                app: entry.source.source_app.as_deref(),
                process_instance: entry.process.process_instance.as_deref(),
                title: entry.source.source_window_title.as_deref(),
                bounds_hash: entry.source.source_window_bounds_hash,
            },
            deadline,
        )?;
    }
    let windows = read_windows(application, context)?;
    if entry.source.source_window_id.is_some() {
        return windows_by_number(&windows, application, entry, duplicates, deadline);
    }
    let window = window_by_title(
        &windows,
        entry.source.source_window_title.as_deref(),
        context,
    )?;
    Ok(window.into_iter().collect())
}

#[cfg(target_os = "macos")]
fn read_windows(
    application: &AXElement,
    context: &mut ResolveReadContext,
) -> Result<Vec<AXElement>, AdapterError> {
    Ok(read_root_array(application, "AXWindows", context)?.unwrap_or_default())
}

#[cfg(target_os = "macos")]
fn windows_by_number(
    windows: &[AXElement],
    application: &AXElement,
    entry: &RefEntry,
    duplicates: DuplicateWindows,
    deadline: agent_desktop_core::Deadline,
) -> Result<Vec<AXElement>, AdapterError> {
    let Some(number) = source_window_number(entry) else {
        return Ok(Vec::new());
    };
    let pid = crate::system::process::process_identity::to_pid_t(entry.process.pid)?;
    let matched = NumberedLookup {
        app: application,
        pid,
        number,
        duplicates,
        deadline,
    }
    .find(windows)?;
    if matched.is_empty() {
        return Err(window_bridge_miss_error(entry));
    }
    Ok(matched)
}

#[cfg(target_os = "macos")]
fn window_by_title(
    windows: &[AXElement],
    source_window_title: Option<&str>,
    context: &mut ResolveReadContext,
) -> Result<Option<AXElement>, AdapterError> {
    let Some(source_window_title) = source_window_title.filter(|title| !title.is_empty()) else {
        return Ok(None);
    };
    let mut found = None;
    for window in windows {
        crate::tree::locator_deadline::remaining(context.deadline)?;
        if super::resolve_ax_read::read_string_with_usage(
            window,
            "AXTitle",
            context.deadline,
            &mut context.usage,
        )?
        .as_deref()
            != Some(source_window_title)
        {
            continue;
        }
        if found.is_some() {
            return Err(AdapterError::ambiguous_target(format!(
                "Multiple windows matched the saved title '{source_window_title}'"
            ))
            .with_details(serde_json::json!({
                "kind": "source_window_title_ambiguous",
                "title": source_window_title,
                "candidate_count_at_least": 2,
            })));
        }
        found = Some(window.clone());
    }
    Ok(found)
}

#[cfg(target_os = "macos")]
fn window_bridge_miss_error(entry: &RefEntry) -> AdapterError {
    AdapterError::new(
        agent_desktop_core::ErrorCode::AppUnresponsive,
        "The verified CoreGraphics window could not be matched to one live AXWindow",
    )
    .with_suggestion("Retry after the application finishes updating its accessibility windows")
    .with_details(serde_json::json!({
        "kind": "resolution_window_bridge_miss",
        "source_window_id": entry.source.source_window_id,
        "complete": false,
        "retryable": true,
    }))
}

#[cfg(target_os = "macos")]
fn add_array(roots: &mut Vec<AXElement>, elements: Option<Vec<AXElement>>) {
    for element in elements.unwrap_or_default() {
        push_unique(roots, element);
    }
}

#[cfg(target_os = "macos")]
fn read_root_array(
    element: &AXElement,
    attribute: &str,
    context: &mut ResolveReadContext,
) -> Result<Option<Vec<AXElement>>, AdapterError> {
    let max_elements = context.usage.child_capacity();
    let read = crate::tree::query::child_read::read_attribute_children(
        element,
        attribute,
        max_elements,
        context.deadline,
    );
    context.stats.reads.counts.child_reads += read.status.attempts;
    context.stats.reads.health.cannot_complete += read.status.health.cannot_complete;
    context.stats.reads.health.native_read_failures += read.status.health.native_read_failures;
    context.stats.reads.health.deadline_exhausted += read.status.health.deadline_exhausted;
    context.stats.traversal.limits.child_count_changes += u64::from(read.status.count_changed);
    context
        .usage
        .note_child_demand(read.total_count, &mut context.stats);
    context.usage.claim_edges(read.elements.len());
    if read.status.api_disabled {
        return Err(AdapterError::permission_denied());
    }
    if read.status.invalid_element || !read.complete || read.truncated() {
        return Err(AdapterError::new(
            agent_desktop_core::ErrorCode::AppUnresponsive,
            format!("Strict resolution could not read {attribute} completely"),
        )
        .with_details(serde_json::json!({
            "kind": "resolution_root_array_incomplete",
            "attribute": attribute,
            "complete": false,
            "total_count": read.total_count,
            "loaded_count": read.elements.len(),
            "count_changed": read.status.count_changed,
            "retryable": true,
        })));
    }
    Ok((read.total_count > 0).then_some(read.elements))
}

#[cfg(target_os = "macos")]
pub(in crate::tree) fn source_window_scope_required(entry: &RefEntry) -> bool {
    matches!(entry.source.source_surface, SnapshotSurface::Window)
        && (entry.source.source_window_id.is_some()
            || entry
                .source
                .source_window_title
                .as_deref()
                .is_some_and(|title| !title.is_empty()))
}

pub(in crate::tree) fn source_window_number(entry: &RefEntry) -> Option<i64> {
    let number = entry
        .source
        .source_window_id
        .as_deref()?
        .strip_prefix("w-")?
        .parse()
        .ok()?;
    (number > 0).then_some(number)
}

fn saved_surface_fallback<T>(
    entry: &RefEntry,
    find_surface: impl FnOnce(i64) -> Result<Option<T>, AdapterError>,
) -> Result<Option<T>, AdapterError> {
    source_window_number(entry).map_or(Ok(None), find_surface)
}

fn surface_or_bridge_error<T>(surface: Option<T>, error: AdapterError) -> Result<T, AdapterError> {
    surface.ok_or(error)
}

#[cfg(test)]
#[path = "resolve_surface_fallback_tests.rs"]
mod surface_fallback_tests;
