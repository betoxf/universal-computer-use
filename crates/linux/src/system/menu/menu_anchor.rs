use crate::system::display::session_capabilities::SessionCapabilities;
use agent_desktop_core::{
    AdapterError, AppInfo, Deadline, ProcessIdentity, SnapshotSurface, WindowInfo,
};

use super::inventory::Inventory;
use super::menu_surface::{PopupReader, find_popups, frame_element, vanished};
use crate::system::SharedBus;
use crate::system::registry::read_registry_for;
use crate::system::registry::registry_app::RegistryApp;
use crate::system::registry::registry_frames::RootRead;
use crate::system::window::surface_read::{SurfaceRead, read_frames_of};
use crate::tree::AtspiElement;

fn owned_by(pid: u32) -> impl Fn(&RegistryApp) -> bool {
    move |app| app.root.pid() == pid
}

/// A frame a popup may be open in, and the window it is when it is one.
type Target = (AtspiElement, Option<WindowInfo>);

/// Prefer each process window; a process without windows is read from its
/// application roots, where a popup frame may live without being a window.
fn targets(
    roots: Vec<AtspiElement>,
    windows: Vec<WindowInfo>,
) -> Result<Vec<Target>, AdapterError> {
    if windows.is_empty() {
        return Ok(roots.into_iter().map(|root| (root, None)).collect());
    }
    windows
        .into_iter()
        .map(|window| Ok((frame_element(&window)?, Some(window))))
        .collect()
}

fn popups_at(reader: &mut Inventory<'_>, window: &AtspiElement) -> Result<bool, AdapterError> {
    reader.select(window);
    match find_popups(reader) {
        Ok(popups) => Ok(!popups.is_empty()),
        Err(error) if vanished(&error) => Ok(false),
        Err(error) => Err(error),
    }
}

fn collect_targets(
    bus: &SharedBus,
    pid: u32,
    deadline: Deadline,
) -> Result<(Vec<Target>, bool), AdapterError> {
    let registry = read_registry_for(bus, Some(pid), deadline)?;
    let owned = owned_by(pid);
    let SurfaceRead {
        windows, outcomes, ..
    } = read_frames_of(
        bus,
        &SessionCapabilities::current(),
        &registry,
        &owned,
        deadline,
    )?;
    let unread = outcomes
        .iter()
        .any(|outcome| outcome.read != RootRead::Read);
    let owners: Vec<&RegistryApp> = registry.apps.iter().filter(|app| owned(app)).collect();
    let roots = owners.iter().map(|app| app.root.clone()).collect();
    Ok((
        targets(
            roots,
            windows.into_iter().map(|window| window.info).collect(),
        )?,
        unread,
    ))
}

/// A closed answer is valid only when every read that could have shown a menu
/// was whole. An incomplete read proves nothing about an unseen menu.
fn settle(incomplete: bool) -> Result<(), AdapterError> {
    if !incomplete {
        return Ok(());
    }
    Err(AdapterError::timeout(
        "The menu state could not be read in full",
    ))
}

/// The first target that holds an open menu, scanned the way `wait --menu`
/// and the snapshot of the menu surface scan. The window is `None` when the
/// menu was found only among the roots of a windowless process.
fn scan_targets(
    bus: &SharedBus,
    (targets, unread): (Vec<Target>, bool),
    deadline: Deadline,
) -> Result<Option<Option<WindowInfo>>, AdapterError> {
    let mut inventory = Inventory::new(bus, deadline);
    let mut incomplete = unread;
    for (frame, window) in targets {
        if popups_at(&mut inventory, &frame)? {
            return Ok(Some(window));
        }
        incomplete |= inventory.incomplete();
    }
    settle(incomplete).map(|()| None)
}

/// The window that holds the open menu of the application, for the menu
/// surface. A closed or unread menu names no window, so the caller keeps its
/// own choice of owner. An application with one target has no other window
/// to hold the menu, so it is not walked, and the scan keeps half of what
/// is left of the deadline.
pub(crate) fn menu_window(
    bus: &SharedBus,
    app: &AppInfo,
    surface: SnapshotSurface,
    deadline: Deadline,
) -> Option<WindowInfo> {
    if surface != SnapshotSurface::Menu {
        return None;
    }
    app.process_instance.as_deref()?;
    let deadline = deadline.capped(deadline.remaining() / 2);
    let found = collect_targets(bus, app.pid.get(), deadline).ok()?;
    (found.0.len() > 1)
        .then(|| scan_targets(bus, found, deadline).ok().flatten().flatten())
        .flatten()
}

/// Whether the process has an open menu now. The wait loop checks process
/// liveness around each read and maps a stopped process to its own error.
pub(crate) fn menu_open(
    bus: &SharedBus,
    process: &ProcessIdentity,
    deadline: Deadline,
) -> Result<bool, AdapterError> {
    let found = collect_targets(bus, process.pid.get(), deadline)?;
    scan_targets(bus, found, deadline).map(|owner| owner.is_some())
}

#[cfg(test)]
#[path = "menu_anchor_tests.rs"]
mod tests;
