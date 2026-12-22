use std::sync::Arc;
use std::time::Instant;

use agent_desktop_core::{
    AdapterError, Deadline, ErrorCode, ObservationRequest, ObservationRoot, ObservationSource,
    ObservedTree, SnapshotSurface,
};

use super::live_read::live_offscreen::toolkit_of;
use super::menu::observe_menu::observe_menu;
use super::observe::projection::project_with;
use super::placement::node_position::place_nodes;
use super::properties::toolkit_trust::{ToolkitKind, kind, read_toolkit, reports_view_ids};
use super::walk::root_facts::RootFacts;
use super::walk::walker::walk_tree_for;
use super::{AtspiElement, WalkLimits, atspi_element};
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::{
    REGISTRY_ROOT_PATH, SharedBus, bus::window_id, process::proc_stat, shell, within,
    x11::MonitorReader,
};
use crate::tree::live_read::display_bounds;
use crate::tree::menu::observe_menu::rooted;
use readiness::{SettleHost, settled_walk};

/// A window of a stopped process cannot be read, so observing it is
/// `APP_UNRESPONSIVE` at once instead of a walk that waits out its budget.
fn refuse_stopped(
    window: &agent_desktop_core::WindowInfo,
    is_stopped: impl Fn(u32) -> bool,
) -> Result<(), AdapterError> {
    if is_stopped(window.pid.get()) {
        return Err(AdapterError::app_unresponsive(&window.app));
    }
    Ok(())
}

fn root_element(root: &ObservationRoot<'_>) -> Result<AtspiElement, AdapterError> {
    match root {
        ObservationRoot::Application { .. } => {
            Err(AdapterError::not_supported("application observation root"))
        }
        ObservationRoot::Window(window) if window.is_process_owner() => {
            Err(AdapterError::app_has_no_window(&window.app))
        }
        ObservationRoot::Window(window) => {
            refuse_stopped(window, proc_stat::is_stopped)?;
            let (bus, path) = window_id::decode(&window.id)?;
            Ok(rooted(&AtspiElement::new(bus, path, window.pid.get())))
        }
        ObservationRoot::Element { handle, .. } => atspi_element(handle).cloned(),
    }
}

fn window_gone(root: &ObservationRoot<'_>, error: AdapterError) -> AdapterError {
    let is_window = matches!(root, ObservationRoot::Window(_));
    let vanished = matches!(
        error.code,
        ErrorCode::AppNotFound | ErrorCode::ElementNotFound
    );
    if is_window && vanished {
        return AdapterError::new(
            ErrorCode::WindowNotFound,
            "The window is gone or its application left the accessibility bus",
        )
        .with_suggestion("Run 'list-windows' to see the windows that exist now")
        .with_platform_detail(error.message);
    }
    error
}

fn require_surface(surface: SnapshotSurface) -> Result<(), AdapterError> {
    match surface {
        SnapshotSurface::Window | SnapshotSurface::Sheet | SnapshotSurface::Alert => Ok(()),
        _ => Err(AdapterError::not_supported("observe_tree for this surface")),
    }
}

#[cfg(test)]
fn observe_with(
    root: ObservationRoot<'_>,
    request: &ObservationRequest,
    host: SettleHost<'_>,
) -> Result<ObservedTree, AdapterError> {
    observe_decorated(root, request, host, None, || None)
}

fn observe_decorated(
    root: ObservationRoot<'_>,
    request: &ObservationRequest,
    mut host: SettleHost<'_>,
    menu: Option<&super::menu::menu_context::MenuContext>,
    read_displays: impl FnOnce() -> Option<Vec<super::Extents>>,
) -> Result<ObservedTree, AdapterError> {
    let request = request.clone().validate()?;
    if let ObservationRoot::Window(window) = &root {
        require_surface(request.surface)?;
        if (host.stopped)(window.pid.get()) {
            return Err(AdapterError::app_unresponsive(&window.app));
        }
    }
    let element = root_element(&root)?;
    let limits = WalkLimits {
        root: RootFacts {
            in_web: element.in_web_document(),
            view_ids: (host.reports_view_ids)(&element),
        },
        ..WalkLimits::for_request(&request)
    };
    let started = Instant::now();
    let (mut walk, settled) = settled_walk(&root, &element, &limits, &request, &mut host)?;
    if !request.observation_mode.identity_only {
        (host.place)(&mut walk)?;
    }
    let complete = walk.complete && settled;
    let displays = read_displays();
    let (subtree, mut stats) = project_with(walk, &limits, menu, displays.as_deref(), host.guid);
    stats.reads.health.deadline_exhausted += u64::from(!complete && request.deadline.is_expired());
    stats.elapsed_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    ObservedTree::from_roots(
        vec![subtree],
        ObservationSource::from_root(&root, request.surface),
        stats,
        complete,
    )
}

/// Observes the tree under a window or an element: the walk, then the
/// projection into core's observed tree. An observation the deadline or a
/// budget cut short is a success that reports `structurally_complete` false.
pub(crate) fn observe_tree(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    root: ObservationRoot<'_>,
    request: &ObservationRequest,
) -> Result<ObservedTree, AdapterError> {
    bus.observing(|| {
        if let ObservationRoot::Window(window) = &root {
            if request.surface == SnapshotSurface::Menu {
                return observe_menu(bus, caps, window, request);
            }
            if shell::kinds::kind_of(request.surface).is_some() {
                return shell::observe_shell(bus, caps, window, request);
            }
        }
        if let ObservationRoot::Element { handle, .. } = &root {
            let element = atspi_element(handle)?;
            if element.is_menu_target() {
                let context =
                    super::menu::menu_context::for_element(bus, element, request.deadline)?
                        .ok_or_else(super::menu::menu_resolve::menu_closed)?;
                return observe_tree_with(bus, caps, root, request, Some(&context));
            }
        }
        observe_tree_with(bus, caps, root, request, None)
    })
}

/// `observe_tree` for a root that is not routed by surface, with the
/// retained-object stamp of an open menu when `menu` is given.
fn observe_tree_with(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    root: ObservationRoot<'_>,
    request: &ObservationRequest,
    menu: Option<&super::menu::menu_context::MenuContext>,
) -> Result<ObservedTree, AdapterError> {
    let guid = guid_for(bus, &root, request.deadline);
    let mut walker = |element: &AtspiElement, limits: &WalkLimits, deadline: Deadline, purpose| {
        walk_tree_for(&bus.get(deadline)?, element, limits, deadline, purpose)
    };
    let mut pause = std::thread::sleep;
    let displays = MonitorReader::new(caps).start_read();
    observe_decorated(
        root,
        request,
        SettleHost {
            walker: &mut walker,
            guid: guid.as_str(),
            place: &mut |walk| place_nodes(bus, caps, walk, request.deadline),
            is_web_process: &|element| {
                let connection = bus.get(request.deadline)?;
                crate::system::within(request.deadline, async {
                    Ok(super::properties::toolkit_trust::read_web_family(
                        connection.inner(),
                        element,
                    )
                    .await?
                    .is_some())
                })
            },
            reports_view_ids: &|element| {
                reports_view_ids(&toolkit_of(bus, element, request.deadline))
            },
            stopped: &crate::system::process::proc_stat::is_stopped,
            pause: &mut pause,
        },
        menu,
        || display_bounds(displays, request.deadline.capped(std::time::Duration::ZERO)),
    )
}

/// The bus guid the refs of an observation are tokened under, or empty for
/// none. A token is issued only for a toolkit whose objects keep their path
/// for one record and whose death can be proved: GTK4, whose dead objects stop
/// answering `GetRole` (P5-5), and GTK3, whose destroyed object still answers
/// `GetRole` for about 16 s (P5-4) but reads an empty name and state set (P5-19).
/// Qt gave a dead path to a new object (L17-15) and a Chromium page can move a
/// node (L42-7), so their refs keep the capture proof.
pub(crate) fn guid_for(bus: &SharedBus, root: &ObservationRoot<'_>, deadline: Deadline) -> String {
    let app = match root {
        ObservationRoot::Window(window) => window_id::decode(&window.id)
            .ok()
            .map(|(bus_name, _)| AtspiElement::new(bus_name, REGISTRY_ROOT_PATH, window.pid.get())),
        ObservationRoot::Element { handle, .. } => atspi_element(handle).ok().map(|element| {
            AtspiElement::new(element.bus_name(), REGISTRY_ROOT_PATH, element.pid())
        }),
        ObservationRoot::Application { .. } => None,
    };
    let Some(app) = app else {
        return String::new();
    };
    let Ok(connection) = bus.get(deadline) else {
        return String::new();
    };
    let connection = connection.inner();
    match within(deadline, read_toolkit(connection, &app)) {
        Ok(toolkit) if issues_tokens(kind(&toolkit)) => connection.server_guid().to_string(),
        _ => String::new(),
    }
}

fn issues_tokens(toolkit: ToolkitKind) -> bool {
    matches!(toolkit, ToolkitKind::Gtk3 | ToolkitKind::Gtk4)
}

pub(super) mod node_evidence;
pub(crate) mod projection;
pub(super) mod readiness;
#[cfg(test)]
#[path = "observe_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "token_scope_tests.rs"]
mod token_scope_tests;

#[cfg(test)]
#[path = "observe_nested_tests.rs"]
mod nested_tests;

#[cfg(test)]
#[path = "observe_settle_tests.rs"]
mod settle_tests;

#[cfg(test)]
#[path = "observe_sampling_tests.rs"]
mod sampling_tests;

#[cfg(test)]
#[path = "observe_connection_tests.rs"]
mod connection_tests;
