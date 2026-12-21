use std::sync::Arc;

use agent_desktop_core::{
    AdapterError, Deadline, LocatorEvidence, NativeHandle, RefEntry, SnapshotSurface,
};
use serde_json::json;
use zbus::Connection;

use super::menu_context::MenuContext;
use super::observe_menu::rooted;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::menu::menu_surface::popups_at;
use crate::system::{SharedBus, owner_process_id, process::process_facts, within};
use crate::tree::AtspiElement;
use crate::tree::live_read::BusReader;
use crate::tree::live_read::reader_scope::with_reader;
use crate::tree::placement::popup_position::{PopupPosition, popup_position_via};
use crate::tree::properties::field::ReadPurpose;
use crate::tree::resolve::Source;
use crate::tree::resolve::path_descent::{Levels, read_level};
use crate::tree::resolve::resolve_anchor::resolve_anchor_from;
use crate::tree::resolve::resolve_errors::{ambiguous, settle_gone, stopped_app};
use crate::tree::resolve::resolve_gate::stored_window;
use crate::tree::resolve::resolve_source::{identity_evidence, server_guid};
use crate::tree::walk::level::Level;

pub(crate) fn is_menu_entry(entry: &RefEntry) -> bool {
    entry.source.source_surface == SnapshotSurface::Menu
}

pub(crate) fn menu_closed() -> AdapterError {
    AdapterError::stale_ref_because("The menu the ref was taken in is no longer open")
    .with_suggestion("Reopen the menu through its opener, take a fresh menu snapshot, and use the new ref. Refreshing a closed menu cannot restore this ref.")
    .with_details(
        json!({
            "kind": "menu_closed",
            "complete": true,
            "retryable": false,
        }),
    )
}

struct MenuSource {
    connection: Connection,
    popup: AtspiElement,
    levels: Option<Levels>,
    deadline: Deadline,
}

impl Source for MenuSource {
    fn bus_guid(&mut self) -> Result<String, AdapterError> {
        server_guid(&self.connection)
    }

    fn verify_window(&mut self, entry: &RefEntry) -> Result<AtspiElement, AdapterError> {
        self.open_window(entry)
    }

    fn is_shell_frame(&mut self, _frame: &AtspiElement) -> bool {
        false
    }

    fn open_window(&mut self, _entry: &RefEntry) -> Result<AtspiElement, AdapterError> {
        let root = rooted(&self.popup);
        self.levels = Some(Levels::new(self.connection.clone(), &root, self.deadline));
        Ok(root)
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
            "A level was read before the popup was opened",
        )
    }

    fn evidence(&mut self, element: &AtspiElement) -> Result<LocatorEvidence, AdapterError> {
        identity_evidence(&self.connection, element, self.deadline)
    }

    fn role_shows_gone(&mut self, _element: &AtspiElement) -> bool {
        false
    }

    fn reads_as_destroyed(&mut self, _element: &AtspiElement) -> bool {
        false
    }

    fn stopped_app(&mut self, pid: u32) -> Option<String> {
        stopped_app(pid)
    }
}

/// Validates the popup binding carried by the matching node in core's shared
/// observation. A unique text match in another popup cannot authorize a rooted
/// find or drill, even though neither operation needs a native handle.
pub(crate) fn validate_observed_context(
    entry: &RefEntry,
    observed_token: Option<&str>,
) -> Result<(), AdapterError> {
    if !is_menu_entry(entry) {
        return Ok(());
    }
    let captured = entry
        .identity
        .retained_object
        .as_deref()
        .and_then(MenuContext::decode)
        .filter(|(_, object)| !object.is_empty());
    let observed = observed_token
        .and_then(MenuContext::decode)
        .filter(|(_, object)| !object.is_empty());
    match (captured, observed) {
        (Some((captured, _)), Some((observed, _))) if captured.matches(&observed) => Ok(()),
        (captured, observed) => Err(context_changed(
            captured.is_some_and(|(context, _)| context.is_complete())
                && observed.is_some_and(|(context, _)| context.is_complete()),
        )),
    }
}

fn context_changed(complete: bool) -> AdapterError {
    AdapterError::stale_ref_because("The open menu no longer proves the captured context")
        .with_suggestion("Keep the menu open, take a fresh menu snapshot, and use the new ref")
        .with_details(json!({
            "kind": if complete { "menu_context_changed" } else { "menu_context_unknown" },
            "complete": complete,
            "retryable": !complete,
        }))
}

/// Resolves a ref taken in a menu: the popup is found again from the window
/// the ref names, because a popup of GTK 3 and of Chromium is a new object on
/// every open, and the stored path descends from that popup. A ref that no
/// open popup answers to is stale, a closed menu most often; one that two
/// open popups answer to is ambiguous.
pub(crate) fn resolve_menu(
    bus: &SharedBus,
    entry: &RefEntry,
    deadline: Deadline,
) -> Result<NativeHandle, AdapterError> {
    let window = stored_window(entry)?;
    window.check_process(&process_facts::lookup(window.pid()), entry)?;
    let connection = bus.get(deadline)?.inner().clone();
    within(deadline, async {
        let owner = owner_process_id(&connection, window.bus()).await;
        window.check_owner(owner, entry)
    })?;
    let popups = popups_at(bus, &window.frame(), deadline)
        .map_err(|error| settle_gone(error, window.pid()))?;
    let mut candidates = Vec::new();
    for popup in popups {
        candidates.push((popup.context, popup.root));
    }
    resolve_contextual(entry, window.frame(), candidates, |popup, scoped_entry| {
        let mut source = MenuSource {
            connection: connection.clone(),
            popup,
            levels: None,
            deadline,
        };
        resolve_anchor_from(&mut source, scoped_entry, None, deadline)
    })
    .map(AtspiElement::into_native_handle)
}

/// Refuses an item whose popup the session no longer maps. An item found in a
/// popup that a session places by its own window, and that no window places
/// any more, belongs to a popup that has closed since the tree was read. The
/// proof runs before an action reaches the item, never during resolution.
pub(crate) fn require_mapped_popup(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    handle: &NativeHandle,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    let Ok(element) = crate::tree::atspi_element(handle) else {
        return Ok(());
    };
    if !element.is_menu_target() {
        return Ok(());
    }
    with_reader(
        (bus, Some(caps)),
        handle,
        deadline,
        ReadPurpose::Bounds,
        |reader, handle| require_mapped_via(reader, handle, deadline),
    )
}

pub(crate) fn require_mapped_via(
    reader: &mut BusReader<'_>,
    handle: &NativeHandle,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    refuse_unmapped(popup_position_via(reader, handle, deadline)?)
}

fn refuse_unmapped(position: PopupPosition) -> Result<(), AdapterError> {
    match position {
        PopupPosition::Placed | PopupPosition::Unplaceable => Ok(()),
        PopupPosition::Unmapped => Err(menu_closed()),
    }
}

fn resolve_contextual(
    entry: &RefEntry,
    owner: AtspiElement,
    candidates: Vec<(MenuContext, AtspiElement)>,
    mut resolve: impl FnMut(AtspiElement, &RefEntry) -> Result<AtspiElement, AdapterError>,
) -> Result<AtspiElement, AdapterError> {
    if candidates.is_empty() {
        return Err(menu_closed());
    }
    let mut landed = Vec::new();
    let mut refusal: Option<AdapterError> = None;
    for (context, popup) in candidates {
        let Some(scoped_entry) = context.entry_for(entry) else {
            let captured = entry
                .identity
                .retained_object
                .as_deref()
                .and_then(MenuContext::decode);
            let complete = context.is_complete()
                && captured.is_some_and(|(captured, _)| captured.is_complete());
            let error = context_changed(complete);
            if !complete || refusal.is_none() {
                refusal = Some(error);
            }
            continue;
        };
        match resolve(popup, &scoped_entry) {
            Ok(mut element) => {
                element.set_menu_owner(&owner);
                landed.push(element);
            }
            Err(error) => refusal = refusal.or(Some(error)),
        }
    }
    choose(landed, refusal)
}

fn choose(
    mut landed: Vec<AtspiElement>,
    refusal: Option<AdapterError>,
) -> Result<AtspiElement, AdapterError> {
    match (landed.len(), refusal) {
        (1, _) => landed.pop().ok_or_else(|| context_changed(true)),
        (0, Some(error)) => Err(error),
        (0, None) => Err(context_changed(true)),
        (count, _) => Err(ambiguous(count)),
    }
}

#[cfg(test)]
#[path = "menu_resolve_tests.rs"]
mod tests;
