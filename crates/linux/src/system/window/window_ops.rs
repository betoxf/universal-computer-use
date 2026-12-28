use std::cmp::Reverse;
use std::sync::Arc;

use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, WindowFilter, WindowInfo};
use serde_json::json;

use super::surface_state::{Stacking, SurfaceState};
use super::window_listing::project;
use crate::system::SharedBus;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::process::proc_scan::find_running;
use crate::system::process::proc_stat;
use crate::system::process::process_state::{require_known_target, stopped_target};
use crate::system::registry::listed_window::ListedWindow;
use crate::system::registry::registry_app::AppQuery;
use crate::system::registry::registry_app::{RegistryApp, named_pids};
use crate::system::registry::registry_frames::AppOutcome;
use crate::system::registry::registry_frames::RootRead;
use crate::system::registry::{read_registry_for, read_registry_query};
use crate::system::signal::signal_inventory::run_pass_with;

/// Marks the focused window and writes what the display servers say into the
/// reported windows.
fn finish_listing(
    windows: &mut [ListedWindow],
    states: &[SurfaceState],
    native: &crate::system::x11::X11Read<crate::system::x11::ClientList>,
    focused: Option<usize>,
) {
    project(windows, states, native);
    if let Some(index) = focused {
        windows[index].info.state.is_focused = true;
    }
}

/// The windows of a pass that named its application, unless none were listed
/// because the application left a frame unanswered: an empty list would then
/// read as a closed window, so the caller is told the read ran out instead.
pub(crate) fn require_answered(
    windows: Vec<ListedWindow>,
    outcomes: &[AppOutcome],
    named: bool,
) -> Result<Vec<ListedWindow>, AdapterError> {
    if named
        && windows.is_empty()
        && outcomes
            .iter()
            .any(|outcome| outcome.read == RootRead::TimedOut)
    {
        require_complete_frames(RootRead::TimedOut)?;
    }
    Ok(windows)
}

pub(crate) fn require_complete_frames(read: RootRead) -> Result<(), AdapterError> {
    if read == RootRead::TimedOut {
        return Err(AdapterError::timeout(
            "The application did not answer in time, so its windows could not be listed",
        )
        .with_details(json!({ "kind": "frames_unanswered" }))
        .with_disposition(DeliverySemantics::not_delivered()));
    }
    Ok(())
}

/// Lists top-level windows, marking the one the sources agree is focused.
pub(crate) fn list_windows(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    filter: &WindowFilter,
    deadline: Deadline,
) -> Result<Vec<WindowInfo>, AdapterError> {
    let admits = |app: &RegistryApp| filter.app.as_deref().is_none_or(|query| app.matches(query));
    let registry = read_registry_query(
        bus,
        &AppQuery {
            pid: None,
            select: &admits,
            enrich: true,
        },
        deadline,
    )?;
    let named = filter
        .app
        .as_deref()
        .map(|query| named_pids(&registry.apps, query));
    let select = |app: &RegistryApp| {
        named
            .as_ref()
            .is_none_or(|pids| pids.contains(&app.root.pid()))
    };
    let stopped = match filter.app.as_deref() {
        Some(query) => {
            require_known_target(&registry, select, query, find_running)?;
            stopped_target(&registry, select, proc_stat::is_stopped)
        }
        None => None,
    };
    let (mut pass, states, native) = run_pass_with(bus, caps, &registry, select, deadline)?;
    let windows = stopped.map_or(Ok(std::mem::take(&mut pass.windows)), Err)?;
    pass.windows = require_answered(windows, &pass.outcomes, filter.app.is_some())?;
    finish_listing(&mut pass.windows, &states, &native, pass.focused);
    let mut ranked: Vec<(ListedWindow, SurfaceState)> =
        pass.windows.into_iter().zip(states).collect();
    if filter.focused_only {
        ranked.retain(|(window, _)| window.info.state.is_focused);
    }
    Ok(front_to_back(ranked)
        .into_iter()
        .map(|window| window.info)
        .collect())
}

fn process_read(outcomes: &[AppOutcome]) -> RootRead {
    if outcomes
        .iter()
        .any(|outcome| outcome.read == RootRead::TimedOut)
    {
        RootRead::TimedOut
    } else {
        RootRead::Read
    }
}

/// The windows of one process, placed as `list_windows` places them. Only
/// that process is read, so an unrelated stopped application costs nothing.
pub(crate) fn windows_of_process(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    pid: u32,
    deadline: Deadline,
) -> Result<(Vec<WindowInfo>, RootRead), AdapterError> {
    let registry = read_registry_for(bus, Some(pid), deadline)?;
    let select = |app: &RegistryApp| app.root.pid() == pid;
    let (mut pass, states, native) = run_pass_with(bus, caps, &registry, select, deadline)?;
    pass.windows = stopped_target(&registry, select, proc_stat::is_stopped)
        .map_or(Ok(std::mem::take(&mut pass.windows)), Err)?;
    let read = process_read(&pass.outcomes);
    finish_listing(&mut pass.windows, &states, &native, pass.focused);
    Ok((
        pass.windows.into_iter().map(|window| window.info).collect(),
        read,
    ))
}

/// The focused window, or none when the available sources do not agree.
pub(crate) fn focused_window(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    deadline: Deadline,
) -> Result<Option<WindowInfo>, AdapterError> {
    let filter = WindowFilter {
        focused_only: true,
        app: None,
    };
    Ok(list_windows(bus, caps, &filter, deadline)?
        .into_iter()
        .next())
}

/// The windows from front to back: the focused window first, then the others
/// from the top of the stacking order to the bottom. A window with no single
/// client in the stack follows those that have one, in the order it was
/// listed; without a stacking order the listing order follows the focused
/// window.
pub(crate) fn front_to_back(windows: Vec<(ListedWindow, SurfaceState)>) -> Vec<ListedWindow> {
    let mut ranked: Vec<(ListedWindow, Option<usize>)> = windows
        .into_iter()
        .map(|(window, state)| {
            let height = match state.stacking {
                Stacking::Height(height) => Some(height),
                Stacking::Unknown => None,
            };
            (window, height)
        })
        .collect();
    ranked.sort_by_key(|(window, height)| {
        (
            !window.info.state.is_focused,
            height.is_none(),
            Reverse(height.unwrap_or_default()),
        )
    });
    ranked.into_iter().map(|(window, _)| window).collect()
}

#[cfg(test)]
#[path = "window_ops_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "window_ops_order_tests.rs"]
mod order_tests;
