use agent_desktop_core::{
    AdapterError, Deadline, LocatorEvidence, NativeHandle, RefEntry, SnapshotSurface,
};
use zbus::Connection;

use super::path_descent::{Levels, read_level};
use super::resolve_anchor::resolve_anchor_from;
use super::resolve_errors::{settle_gone, stopped_app, unanswered};
use super::resolve_gate::stored_window;
use crate::system::{SharedBus, owner_process_id, process::process_facts, shell, within};
use crate::tree::menu::menu_resolve::resolve_menu;
use crate::tree::observe::node_evidence::read_evidence;
use crate::tree::properties::absence::{Liveness, reads_as_destroyed, role_shows_gone};
use crate::tree::properties::field::ReadPurpose;
use crate::tree::properties::node_read::read_node_for;
use crate::tree::resolve::{Source, resolve};
use crate::tree::walk::level::Level;
use crate::tree::walk::walker::walk_tree;
use crate::tree::{AtspiElement, WalkLimits};

/// Reads a resolution from the shared accessibility connection, every call
/// racing the caller's deadline.
pub(crate) struct BusSource<'a> {
    bus: &'a SharedBus,
    connection: Connection,
    levels: Option<Levels>,
    deadline: Deadline,
}

impl<'a> BusSource<'a> {
    pub(crate) fn open(bus: &'a SharedBus, deadline: Deadline) -> Result<Self, AdapterError> {
        let connection = bus.get(deadline)?.inner().clone();
        Ok(Self {
            bus,
            connection,
            levels: None,
            deadline,
        })
    }
}

pub(crate) fn server_guid(connection: &Connection) -> Result<String, AdapterError> {
    Ok(connection.server_guid().to_string())
}

pub(crate) fn identity_evidence(
    connection: &Connection,
    element: &AtspiElement,
    deadline: Deadline,
) -> Result<LocatorEvidence, AdapterError> {
    let read = within(
        deadline,
        read_evidence(connection, element, ReadPurpose::Identity),
    )?;
    match read.liveness {
        Liveness::TimedOut => Err(unanswered()),
        _ => Ok(read.evidence),
    }
}

impl Source for BusSource<'_> {
    fn bus_guid(&mut self) -> Result<String, AdapterError> {
        server_guid(&self.connection)
    }

    fn verify_window(&mut self, entry: &RefEntry) -> Result<AtspiElement, AdapterError> {
        let window = stored_window(entry)?;
        window.check_process(&process_facts::lookup(window.pid()), entry)?;
        let frame = window.frame();
        if shell::is_shell_element(&frame) {
            if let Some(id) = entry.source.source_window_id.as_deref() {
                shell::hit::verify(self.bus, id, self.deadline)?;
            }
        }
        let connection = &self.connection;
        within(self.deadline, async {
            let (_, liveness) = read_node_for(connection, &frame, ReadPurpose::Frame)
                .await
                .map_err(|error| settle_gone(error, window.pid()))?;
            if liveness == Liveness::TimedOut {
                return Err(unanswered());
            }
            let owner = owner_process_id(connection, window.bus()).await;
            window.check_owner(owner, entry)
        })?;
        self.levels = Some(Levels::new(connection.clone(), &frame, self.deadline));
        Ok(frame)
    }

    fn is_shell_frame(&mut self, frame: &AtspiElement) -> bool {
        shell::is_shell_element(frame)
    }

    fn open_window(&mut self, entry: &RefEntry) -> Result<AtspiElement, AdapterError> {
        let frame = self.verify_window(entry)?;
        let frame = if matches!(
            entry.source.source_surface,
            SnapshotSurface::Sheet | SnapshotSurface::Alert
        ) {
            let walk = walk_tree(self.bus, &frame, &WalkLimits::default(), self.deadline)?;
            if crate::tree::surfaces::is_surface(
                &walk.root.payload.node,
                entry.source.source_surface,
            ) {
                frame
            } else {
                if !walk.complete
                    || crate::tree::surfaces::nested_dialog::is_incomplete_surface(
                        &walk.root,
                        entry.source.source_surface,
                    )
                {
                    return Err(
                        agent_desktop_core::refs::resolve_errors::identity_unknown_error(entry),
                    );
                }
                let dialogs = crate::tree::surfaces::nested_dialog::find_surface(
                    &walk.root,
                    entry.source.source_surface,
                );
                match dialogs.as_slice() {
                    [dialog] => dialog.element.clone(),
                    [] => return Err(super::resolve_errors::no_candidate()),
                    _ => return Err(super::resolve_errors::ambiguous(dialogs.len())),
                }
            }
        } else {
            frame
        };
        self.levels = Some(Levels::new(self.connection.clone(), &frame, self.deadline));
        Ok(frame)
    }

    fn level(
        &mut self,
        element: &AtspiElement,
        toward: Option<usize>,
    ) -> Result<Level<AtspiElement>, AdapterError> {
        read_level(
            self.levels.as_mut(),
            element,
            toward,
            "A level was read before the window was opened",
        )
    }

    fn evidence(&mut self, element: &AtspiElement) -> Result<LocatorEvidence, AdapterError> {
        identity_evidence(&self.connection, element, self.deadline)
    }

    fn role_shows_gone(&mut self, element: &AtspiElement) -> bool {
        let connection = &self.connection;
        within(self.deadline, async {
            Ok(role_shows_gone(connection, element).await)
        })
        .unwrap_or(false)
    }

    fn reads_as_destroyed(&mut self, element: &AtspiElement) -> bool {
        let connection = &self.connection;
        within(self.deadline, async {
            Ok(reads_as_destroyed(connection, element).await)
        })
        .unwrap_or(false)
    }

    fn stopped_app(&mut self, pid: u32) -> Option<String> {
        stopped_app(pid)
    }
}

/// Resolves a stored ref against the live accessibility tree, or against the
/// tray or menu it was captured from. The element comes back as a native
/// handle that carries the window frame and web context it was found under.
pub(crate) fn resolve_element_strict(
    bus: &SharedBus,
    entry: &RefEntry,
    deadline: Deadline,
) -> Result<NativeHandle, AdapterError> {
    if crate::system::tray::owns(entry) {
        return crate::system::tray::resolve(entry, deadline);
    }
    if entry.source.source_surface == SnapshotSurface::Menu {
        return resolve_menu(bus, entry, deadline);
    }
    let mut source = BusSource::open(bus, deadline)?;
    resolve(&mut source, entry, deadline).map(AtspiElement::into_native_handle)
}

/// Lands the element a locator match names by its stored path, gated by the
/// window it was taken in. The handle carries the same ancestry a strict
/// resolution gives, so the observation of the element seeds from it. A tray
/// or menu entry has no window path, so it resolves strictly instead.
pub(crate) fn resolve_locator_anchor(
    bus: &SharedBus,
    entry: &RefEntry,
    base: Option<&NativeHandle>,
    deadline: Deadline,
) -> Result<NativeHandle, AdapterError> {
    let base = base.map(crate::tree::element::atspi_element).transpose()?;
    if crate::system::tray::owns(entry) || crate::tree::menu::menu_resolve::is_menu_entry(entry) {
        if base.is_some() {
            return Err(AdapterError::not_supported(
                "resolve_locator_anchor from a base element",
            ));
        }
        return resolve_element_strict(bus, entry, deadline);
    }
    let mut source = BusSource::open(bus, deadline)?;
    resolve_anchor_from(&mut source, entry, base, deadline).map(AtspiElement::into_native_handle)
}

#[cfg(test)]
#[path = "resolve_source_tests.rs"]
mod tests;
