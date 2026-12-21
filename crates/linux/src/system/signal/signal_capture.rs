use super::signal_inventory::{Pass, run_pass_with, skipped_selected};
use crate::system::SharedBus;
use crate::system::app::app_ops::{info, one_entry_per_process};
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::focus::focus_is_indeterminate;
use crate::system::menu::inventory::Inventory;
use crate::system::menu::inventory::scan_windows;
use crate::system::menu::surfaces::NestedScan;
use crate::system::process::proc_stat;
use crate::system::process::process_state::first_stopped;
use crate::system::registry::listed_window::ListedWindow;
use crate::system::registry::registry_app::{RegistryApp, named_pids};
use crate::system::registry::registry_frames::RootRead;
use crate::system::registry::{Registry, read_registry_for};
use agent_desktop_core::AppInfo;
use agent_desktop_core::{
    AdapterError, Deadline, ErrorCode, SignalBaseline, SignalCompleteness, SignalFilter,
};
use agent_desktop_core::{SnapshotSurface, SurfaceSignal};
use serde_json::json;
use std::collections::BTreeSet;

fn scope_of(filter: &SignalFilter) -> Scope {
    if filter.app.is_some() || filter.process.is_some() {
        Scope::Scoped
    } else {
        Scope::Unscoped
    }
}

/// The applications a filter selects: a pinned process by its pid, or the
/// ones the app query names by the core rule over the whole registry read.
pub(in crate::system) fn selector<'a>(
    filter: &'a SignalFilter,
    registry: &Registry,
) -> impl Fn(&RegistryApp) -> bool + 'a {
    let named = filter
        .app
        .as_deref()
        .map(|query| named_pids(&registry.apps, query));
    move |app| match &filter.process {
        Some(process) => app.root.pid() == process.pid.get(),
        None => named
            .as_ref()
            .is_none_or(|pids| pids.contains(&app.root.pid())),
    }
}

fn stopped_scoped_target(
    registry: &Registry,
    select: &dyn Fn(&RegistryApp) -> bool,
    is_stopped: impl Fn(u32) -> bool,
) -> Option<AdapterError> {
    let app = first_stopped(registry, select, is_stopped)?;
    Some(
        AdapterError::app_unresponsive(&app.name).with_details(json!({
            "app": app.name,
            "pid": app.root.pid(),
            "process_instance": app.facts.instance,
            "retryable": false,
        })),
    )
}

fn registry_pid(filter: &SignalFilter) -> Option<u32> {
    filter.process.as_ref().map(|process| process.pid.get())
}

/// A capture that finished after its deadline is not published.
fn publish(baseline: SignalBaseline, deadline: Deadline) -> Result<SignalBaseline, AdapterError> {
    deadline.ensure_remaining()?;
    Ok(baseline)
}

fn assemble(
    registry: &Registry,
    pass: &Pass,
    scope: Scope,
    nested: &NestedScan,
    unread: bool,
) -> SignalBaseline {
    let read = pass
        .outcomes
        .iter()
        .all(|outcome| outcome.read == RootRead::Read)
        && !unread;
    let scoped = scope == Scope::Scoped;
    let surfaces = if scoped {
        let mut surfaces = sheet_signals(&pass.windows, &registry.apps);
        surfaces.extend(nested_surface_signals(
            nested,
            &pass.windows,
            &registry.apps,
        ));
        surfaces
    } else {
        Vec::new()
    };
    SignalBaseline {
        windows: pass.infos(),
        apps: apps_of(&pass.windows, &registry.apps),
        surfaces,
        completeness: SignalCompleteness {
            windows: read
                && pass.menu_focus_complete
                && !focus_is_indeterminate(&pass.candidates, pass.focused),
            apps: read,
            surfaces: scoped && read && nested.complete,
        },
    }
}

fn capture(
    bus: &SharedBus,
    filter: &SignalFilter,
    deadline: Deadline,
) -> Result<SignalBaseline, AdapterError> {
    deadline.ensure_remaining()?;
    let scope = scope_of(filter);
    let registry = read_registry_for(bus, registry_pid(filter), deadline)?;
    let select = selector(filter, &registry);
    if scope == Scope::Scoped
        && let Some(error) = stopped_scoped_target(&registry, &select, proc_stat::is_stopped)
    {
        return Err(error);
    }
    let (pass, _, _) = run_pass_with(
        bus,
        &SessionCapabilities::current(),
        &registry,
        &select,
        deadline,
    )?;
    let nested = match scope {
        Scope::Scoped => {
            let mut inventory = Inventory::new(bus, deadline);
            scan_windows(&pass.windows, |window| inventory.read(window))
        }
        Scope::Unscoped => NestedScan::complete_and_empty(),
    };
    let unread = skipped_selected(&registry, &pass, &select);
    publish(assemble(&registry, &pass, scope, &nested, unread), deadline)
}

/// What the desktop looks like now, for core's `wait --event` to diff. The
/// filter selects apps before any frame is read. Every error that leaves is
/// `TIMEOUT`, `APP_UNRESPONSIVE` for a stopped scoped target, or the fatal
/// missing-bus error.
pub(crate) fn capture_signal_baseline(
    bus: &SharedBus,
    filter: &SignalFilter,
    deadline: Deadline,
) -> Result<SignalBaseline, AdapterError> {
    capture(bus, filter, deadline)
        .map_err(|error| narrow(error, scope_of(filter), deadline, || bus.forget_cached()))
}

/// The applications that own at least one listed window, one entry per
/// process. A helper that answers on the registry with no frame never
/// appears, and a window that opens under a running process adds no app.
pub(crate) fn apps_of(windows: &[ListedWindow], registry_apps: &[RegistryApp]) -> Vec<AppInfo> {
    let owners: BTreeSet<usize> = windows.iter().map(|window| window.app).collect();
    one_entry_per_process(
        owners
            .into_iter()
            .filter_map(|index| registry_apps.get(index))
            .map(|app| info(app, true))
            .collect(),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    Unscoped,
    Scoped,
}

fn is_bus_unavailable(error: &AdapterError) -> bool {
    error.code == ErrorCode::PlatformNotSupported && !error.permits_retry_by_default()
}

fn as_timeout(error: &AdapterError) -> AdapterError {
    let cause = error
        .platform_detail
        .clone()
        .unwrap_or_else(|| error.message.clone());
    AdapterError::timeout("The desktop could not be read in time")
        .with_platform_detail(format!("{:?}: {cause}", error.code))
}

/// Narrows every failure of a capture to the three codes core's poll loop
/// understands. A scoped target confirmed stopped stays `APP_UNRESPONSIVE`
/// and a missing accessibility bus stays fatal; everything else is
/// `TIMEOUT`, so one flaky read never aborts a wait or a batch. A fault that
/// arrived as `INTERNAL` also drops the cached connection so the next poll
/// reconnects.
pub(crate) fn narrow(
    error: AdapterError,
    scope: Scope,
    deadline: Deadline,
    forget: impl FnOnce(),
) -> AdapterError {
    if is_bus_unavailable(&error) {
        return error;
    }
    if error.code == ErrorCode::AppUnresponsive && scope == Scope::Scoped {
        return error;
    }
    if error.code == ErrorCode::Internal {
        forget();
    }
    if deadline.is_expired() {
        return deadline.timeout_error();
    }
    if error.code == ErrorCode::Timeout {
        return error;
    }
    as_timeout(&error)
}

fn surface_signal(
    app: &RegistryApp,
    kind: SnapshotSurface,
    id: String,
    title: Option<String>,
) -> SurfaceSignal {
    SurfaceSignal {
        kind,
        app: app.name.clone(),
        pid: app.root.pid().into(),
        process_instance: app.facts.instance.clone(),
        id,
        title,
    }
}

/// One `Sheet` signal for every listed window the shared sheet predicate
/// accepts. The window stays in the window list too, so a dialog is one
/// `window-opened` and one `surface-appeared`, keyed on its id and never on
/// its name.
pub(crate) fn sheet_signals(
    windows: &[ListedWindow],
    registry_apps: &[RegistryApp],
) -> Vec<SurfaceSignal> {
    windows
        .iter()
        .filter(|window| window.sheet)
        .filter_map(|window| {
            let app = registry_apps.get(window.app)?;
            Some(surface_signal(
                app,
                SnapshotSurface::Sheet,
                window.info.id.clone(),
                Some(window.info.title.clone()).filter(|title| !title.is_empty()),
            ))
        })
        .collect()
}

/// Maps dialogs and menus found inside windows to their owning process.
/// Sheets precede menus so callers preserve the established signal ordering.
pub(crate) fn nested_surface_signals(
    scan: &NestedScan,
    windows: &[ListedWindow],
    registry_apps: &[RegistryApp],
) -> Vec<SurfaceSignal> {
    [
        (SnapshotSurface::Sheet, scan.found.as_slice()),
        (SnapshotSurface::Menu, scan.menus.as_slice()),
    ]
    .into_iter()
    .flat_map(|(kind, entries)| {
        entries.iter().filter_map(move |nested| {
            let app = registry_apps.get(windows.get(nested.window)?.app)?;
            Some(surface_signal(
                app,
                kind,
                nested.id.clone(),
                nested.title.clone(),
            ))
        })
    })
    .collect()
}

#[cfg(test)]
#[path = "signal_capture_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "signal_capture_fixture_tests.rs"]
mod signal_capture_fixture;

#[cfg(test)]
#[path = "signal_capture_select_tests.rs"]
mod select_tests;

#[cfg(test)]
#[path = "signal_population_tests.rs"]
mod population_tests;

#[cfg(test)]
#[path = "signal_boundary_tests.rs"]
mod signal_boundary_tests;

#[cfg(test)]
#[path = "signal_surfaces_tests.rs"]
mod signal_surfaces_tests;
