//! The toplevel handles a compositor lists, read once per call. Properties:
//! the foreign-toplevel manager is bound where advertised and the list
//! protocol otherwise; a compositor that advertises neither, a missing socket
//! and a broken stream are "no answer"; an advertised manager with no
//! toplevel is an empty list; a handle that closed inside the read is dropped;
//! nothing survives the call, because the connection ends with it. The handles
//! carry a title and an app id and nothing that proves which window they name.
use std::path::Path;

use agent_desktop_core::{AdapterError, Deadline, WindowInfo};
use wayland_client::backend::ObjectId;
use wayland_client::protocol::wl_callback::{self, WlCallback};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, event_created_child};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_handle_v1::{
    self, ExtForeignToplevelHandleV1,
};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_list_v1::{
    self, ExtForeignToplevelListV1,
};
use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_handle_v1::{
    self, State as HandleState, ZwlrForeignToplevelHandleV1,
};
use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_manager_v1::{
    self, ZwlrForeignToplevelManagerV1,
};

use super::toplevel_hint::{HintMatch, ToplevelHint, activated_agrees, classify};
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::display::wayland_registry::{HoldsRegistry, Link, RegistryRecord, open};

const MANAGER_INTERFACE: &str = "zwlr_foreign_toplevel_manager_v1";
const LIST_INTERFACE: &str = "ext_foreign_toplevel_list_v1";
const MANAGER_VERSION: u32 = 3;
const LIST_VERSION: u32 = 1;
const HINT_READ: std::time::Duration = std::time::Duration::from_millis(500);

/// The open toplevels of the compositor on `path`, or `None` when nothing
/// there answers or neither protocol is advertised.
pub(crate) fn read_path(
    path: &Path,
    deadline: Deadline,
) -> Result<Option<Vec<ToplevelHint>>, AdapterError> {
    match open::<State>(path, deadline)? {
        Some(link) => read_handles(link, deadline),
        None => Ok(None),
    }
}

/// How far the window ties to a toplevel handle on a Wayland desktop; a read
/// that gets no answer is no match.
pub(crate) fn hint_for(
    caps: &SessionCapabilities,
    win: &WindowInfo,
    deadline: Deadline,
) -> HintMatch {
    let DesktopTransport::Wayland(path) = caps.desktop() else {
        return HintMatch::None;
    };
    match read_path(path, deadline.capped(HINT_READ)) {
        Ok(Some(handles)) => classify(&win.title, None, &handles),
        _ => HintMatch::None,
    }
}

/// Whether the compositor's activated toplevel is the one titled `title`. No
/// Wayland transport, no answer, or no activation state cannot prove it.
pub(crate) fn activated_for(caps: &SessionCapabilities, title: &str, deadline: Deadline) -> bool {
    let DesktopTransport::Wayland(path) = caps.desktop() else {
        return false;
    };
    match read_path(path, deadline.capped(HINT_READ)) {
        Ok(Some(handles)) => activated_agrees(title, &handles),
        _ => false,
    }
}

fn read_handles(
    mut link: Link<State>,
    deadline: Deadline,
) -> Result<Option<Vec<ToplevelHint>>, AdapterError> {
    let mut state = State::default();
    if !link.roundtrip(&mut state, deadline)? {
        return Ok(None);
    }
    let qh = link.handle();
    let manager = state.record.advertised(MANAGER_INTERFACE).first().copied();
    let list = state.record.advertised(LIST_INTERFACE).first().copied();
    if manager.is_none() && list.is_none() {
        return Ok(None);
    }
    let _manager = manager.map(|(global, version)| -> ZwlrForeignToplevelManagerV1 {
        link.registry()
            .bind(global, version.min(MANAGER_VERSION), &qh, ())
    });
    let _list =
        list.filter(|_| manager.is_none())
            .map(|(global, version)| -> ExtForeignToplevelListV1 {
                link.registry()
                    .bind(global, version.min(LIST_VERSION), &qh, ())
            });
    if !link.roundtrip(&mut state, deadline)? {
        return Ok(None);
    }
    Ok(Some(
        state
            .handles
            .into_iter()
            .map(|(_, handle)| handle)
            .filter(|handle| !handle.closed)
            .collect(),
    ))
}

#[derive(Default)]
struct State {
    record: RegistryRecord,
    handles: Vec<(ObjectId, ToplevelHint)>,
}

impl State {
    fn handle_of(&mut self, id: ObjectId) -> &mut ToplevelHint {
        let at = match self.handles.iter().position(|(known, _)| *known == id) {
            Some(at) => at,
            None => {
                self.handles.push((id, ToplevelHint::default()));
                self.handles.len() - 1
            }
        };
        &mut self.handles[at].1
    }
}

fn names_activated(state: &[u8]) -> bool {
    state
        .chunks_exact(4)
        .map(|chunk| u32::from_ne_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
        .any(|value| value == u32::from(HandleState::Activated))
}

impl HoldsRegistry for State {
    fn record(&mut self) -> &mut RegistryRecord {
        &mut self.record
    }
}

impl Dispatch<WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        _: &WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.record.apply(event);
    }
}

impl Dispatch<WlCallback, ()> for State {
    fn event(
        state: &mut Self,
        _: &WlCallback,
        event: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.record.finish_sync(event);
    }
}

impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ZwlrForeignToplevelManagerV1,
        _: zwlr_foreign_toplevel_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }

    event_created_child!(State, ZwlrForeignToplevelManagerV1, [
        zwlr_foreign_toplevel_manager_v1::EVT_TOPLEVEL_OPCODE => (ZwlrForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<ZwlrForeignToplevelHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ZwlrForeignToplevelHandleV1,
        event: zwlr_foreign_toplevel_handle_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let handle = state.handle_of(proxy.id());
        match event {
            zwlr_foreign_toplevel_handle_v1::Event::Title { title } => handle.title = Some(title),
            zwlr_foreign_toplevel_handle_v1::Event::AppId { app_id } => {
                handle.app_id = Some(app_id);
            }
            zwlr_foreign_toplevel_handle_v1::Event::State { state } => {
                handle.activated = names_activated(&state);
                handle.activation_known = true;
            }
            zwlr_foreign_toplevel_handle_v1::Event::Closed => handle.closed = true,
            _ => {}
        }
    }
}

impl Dispatch<ExtForeignToplevelListV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ExtForeignToplevelListV1,
        _: ext_foreign_toplevel_list_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }

    event_created_child!(State, ExtForeignToplevelListV1, [
        ext_foreign_toplevel_list_v1::EVT_TOPLEVEL_OPCODE => (ExtForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<ExtForeignToplevelHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ExtForeignToplevelHandleV1,
        event: ext_foreign_toplevel_handle_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let handle = state.handle_of(proxy.id());
        match event {
            ext_foreign_toplevel_handle_v1::Event::Title { title } => handle.title = Some(title),
            ext_foreign_toplevel_handle_v1::Event::AppId { app_id } => {
                handle.app_id = Some(app_id);
            }
            ext_foreign_toplevel_handle_v1::Event::Closed => handle.closed = true,
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "wayland_toplevels_tests.rs"]
mod tests;
