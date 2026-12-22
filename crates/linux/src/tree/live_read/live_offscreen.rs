use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use agent_desktop_core::Deadline;
use futures_util::future::join3;
use zbus::Connection;

use super::display_bounds;
pub(crate) use super::popup_owner::popup_owner;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::window::surface_share::read_surface_shared;
use crate::system::x11::protocol::FrameWindow;
use crate::system::x11::protocol::WindowX11State;
use crate::system::x11::stacking::frame_window_state;
use crate::system::x11::{DisplayReader, MonitorReader};
use crate::system::{ACCESSIBLE_INTERFACE, REGISTRY_ROOT_PATH, SharedBus, shell, within};
use crate::tree::placement::Placement;
use crate::tree::placement::offscreen::{OffscreenInput, offscreen};
use crate::tree::placement::transform::{Transform, Uncalibrated};
use crate::tree::properties::node_read::call;
use crate::tree::properties::toolkit_id::ToolkitId;
use crate::tree::properties::toolkit_trust::{read_toolkit, reports_global_position};
use crate::tree::surfaces::window_extents::read_window_extents;
use crate::tree::surfaces::window_tie::WindowTie;
use crate::tree::vocabulary::states::{ICONIFIED, StateBits};
use crate::tree::{AtspiElement, Extents};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ToolkitKey {
    bus_guid: String,
    owner: String,
    instance: String,
}

const MEMO_CAPACITY: usize = 256;

#[derive(Default)]
struct MemoState {
    entries: HashMap<ToolkitKey, ToolkitId>,
    order: VecDeque<ToolkitKey>,
}

impl MemoState {
    fn insert(&mut self, key: ToolkitKey, toolkit: ToolkitId) {
        if self.entries.insert(key.clone(), toolkit).is_none() {
            self.order.push_back(key);
        }
        while self.order.len() > MEMO_CAPACITY {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            }
        }
    }
}

type ToolkitMemo = Mutex<MemoState>;

fn known_toolkits() -> &'static ToolkitMemo {
    static KNOWN: OnceLock<ToolkitMemo> = OnceLock::new();
    KNOWN.get_or_init(Mutex::default)
}

fn remembered_or_read(
    memo: &ToolkitMemo,
    key: Option<ToolkitKey>,
    read: impl FnOnce() -> ToolkitId,
) -> ToolkitId {
    let remembered = key.as_ref().and_then(|key| {
        memo.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entries
            .get(key)
            .cloned()
    });
    if let Some(known) = remembered {
        return known;
    }
    let read = read();
    if let (Some(key), Some(_)) = (key, read.name.as_ref()) {
        memo.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, read.clone());
    }
    read
}

/// The toolkit of the application `element` belongs to. An application keeps
/// its toolkit for as long as its process instance owns its unique bus name on
/// one bus, so a toolkit that was read is remembered under that bus guid, owner
/// and instance and costs no call afterwards; a read that gave no toolkit name,
/// or an application whose instance cannot be read, is not remembered.
pub(crate) fn toolkit_of(bus: &SharedBus, element: &AtspiElement, deadline: Deadline) -> ToolkitId {
    let Ok(connection) = bus.get(deadline) else {
        return ToolkitId::default();
    };
    let key = crate::system::process::process_facts::read(element.pid()).map(|facts| ToolkitKey {
        bus_guid: connection.inner().server_guid().to_string(),
        owner: element.bus_name().to_owned(),
        instance: facts.instance,
    });
    remembered_or_read(known_toolkits(), key, || {
        let root = AtspiElement::new(element.bus_name(), REGISTRY_ROOT_PATH, element.pid());
        within(deadline, async {
            read_toolkit(connection.inner(), &root).await
        })
        .unwrap_or_default()
    })
}

/// Whether the application of `element` reports screen positions that are
/// global.
pub(crate) fn global_position(bus: &SharedBus, element: &AtspiElement, deadline: Deadline) -> bool {
    reports_global_position(&toolkit_of(bus, element, deadline))
}

/// The frame's iconified bit and screen extents. A missing or unreadable
/// state leaves iconification unknown; unreadable extents remain absent
/// rather than becoming empty values.
pub(crate) struct FrameRead {
    pub(crate) iconified: Option<bool>,
    role: Option<u32>,
    pub(crate) screen: Option<Extents>,
}

async fn read_frame(connection: &Connection, frame: &AtspiElement) -> FrameRead {
    let (state, extents, role) = join3(
        call(connection, frame, ACCESSIBLE_INTERFACE, "GetState", &()),
        shell::light::extents_of(connection, frame),
        call(connection, frame, ACCESSIBLE_INTERFACE, "GetRole", &()),
    )
    .await;
    let words = state
        .ok()
        .and_then(|reply| reply.body().deserialize::<Vec<u32>>().ok())
        .filter(|words| !words.is_empty());
    FrameRead {
        role: role
            .ok()
            .and_then(|reply| reply.body().deserialize::<u32>().ok()),
        iconified: words.map(|words| StateBits::new(&words).has(ICONIFIED)),
        screen: extents,
    }
}

fn wholly_outside(placement: &Placement) -> bool {
    offscreen(OffscreenInput {
        node: placement.node,
        frame: placement.frame,
        container: placement.container,
        visible: true,
        showing: true,
        sentinel: false,
        minimized: Some(false),
    }) == Some(true)
}

/// Reads where `element` sits in its window once: its own rectangle, the
/// frame's and the scroll container's in window coordinates, whether the frame
/// is iconified, the toolkit, and what the display server says about the
/// window, and the displays the screen rectangle is judged against. Every part
/// that could not be read stays absent; nothing is guessed.
pub(crate) fn placement(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    element: &AtspiElement,
    deadline: Deadline,
) -> Placement {
    if shell::is_shell_element(element) {
        return shell::live_state::placement(bus, element, deadline);
    }
    let pending = MonitorReader::new(caps).start_read();
    let mut placed = place(caps, bus, element, deadline);
    placed.displays = display_bounds(pending, deadline);
    placed
}

/// [`placement`] without the display list, for aiming a pointer: nothing
/// that aims reads the displays.
pub(crate) fn pointer_placement(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    element: &AtspiElement,
    deadline: Deadline,
) -> Placement {
    if shell::is_shell_element(element) {
        return shell::live_state::placement(bus, element, deadline);
    }
    place(caps, bus, element, deadline)
}

/// Only the transform of the element's frame and its toolkit: what a global
/// toolkit's bounds need to be put in X pixels, with none of the window
/// rectangles that the state projection reads.
pub(crate) fn transform_placement(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    element: &AtspiElement,
    deadline: Deadline,
) -> Placement {
    if shell::is_shell_element(element) {
        return shell::live_state::placement(bus, element, deadline);
    }
    Placement {
        toolkit: toolkit_of(bus, element, deadline),
        transform: element
            .frame()
            .and_then(|frame| {
                read_surface_shared(bus, caps, frame, deadline)
                    .ok()
                    .flatten()
            })
            .and_then(|(_, state)| state.pointer_transform()),
        ..Placement::default()
    }
}

fn place(
    caps: &Arc<SessionCapabilities>,
    bus: &SharedBus,
    element: &AtspiElement,
    deadline: Deadline,
) -> Placement {
    let toolkit = toolkit_of(bus, element, deadline);
    let mut placed = Placement {
        node: read_window_extents(bus, element, deadline),
        container: element
            .scroll_container()
            .and_then(|container| read_window_extents(bus, container, deadline)),
        wayland_unplaced: !reports_global_position(&toolkit)
            && matches!(caps.desktop(), DesktopTransport::Wayland(_)),
        toolkit,
        ..Placement::default()
    };
    let (Some(frame), Ok(connection)) = (element.frame(), bus.get(deadline)) else {
        return placed;
    };
    placed.frame = read_window_extents(bus, frame, deadline);
    let read = within(deadline, async {
        Ok(read_frame(connection.inner(), frame).await)
    });
    let Ok(read) = read else {
        return placed;
    };
    placed.frame_iconified = read.iconified;
    if element.is_menu_target()
        && matches!(
            read.role,
            Some(
                crate::tree::vocabulary::role_numbers::MENU
                    | crate::tree::vocabulary::role_numbers::TOGGLE_BUTTON
            )
        )
        && crate::tree::properties::toolkit_trust::kind(&placed.toolkit)
            == crate::tree::properties::toolkit_trust::ToolkitKind::Gtk3
    {
        let popup = within(deadline, async {
            Ok(read_frame(connection.inner(), element).await)
        })
        .ok()
        .and_then(|read| read.screen)
        .zip(placed.node)
        .and_then(|(screen, window)| {
            DisplayReader::new(caps).popup_containing(
                element.pid(),
                (screen, window),
                popup_owner(bus, caps, element, deadline),
                deadline,
            )
        });
        apply_popup(&mut placed, popup);
        return placed;
    }
    let global = reports_global_position(&placed.toolkit);
    let skipped = placed.frame_iconified == Some(true) || (wholly_outside(&placed) && global);
    let window = std::cell::Cell::new(FrameWindow::Unknown);
    let transform = std::cell::Cell::new(None);
    let popup_frame = crate::tree::placement::popup_frame::uses_popup_origin(
        read.role,
        &placed.toolkit,
        element.is_menu_target(),
    );
    let (popup_origin, x11) = select_frame_origin(
        popup_frame,
        placed.frame,
        |size| {
            DisplayReader::new(caps).popup_origin(
                frame.pid(),
                size,
                popup_owner(bus, caps, element, deadline),
                deadline,
            )
        },
        || {
            if skipped {
                return None;
            }
            let found = match read_surface_shared(bus, caps, frame, deadline) {
                Ok(Some((_, state))) => {
                    transform.set(state.pointer_transform());
                    frame_window_state(&DisplayReader::new(caps), deadline, &state)
                }
                Ok(None) | Err(_) => FrameWindow::Unknown,
            };
            window.set(found);
            match found {
                FrameWindow::Client(state) => Some(state),
                FrameWindow::Tied { .. } | FrameWindow::Unknown => None,
            }
        },
    );
    if popup_origin.is_none()
        && popup_frame
        && placed.frame.is_some_and(|logical| {
            DisplayReader::new(caps).popup_is_scaled(
                frame.pid(),
                (logical.width, logical.height),
                popup_owner(bus, caps, element, deadline),
                deadline,
            )
        })
    {
        transform.set(Some(Transform::Uncalibrated(Uncalibrated::PopupUnmeasured)));
    }
    placed.tie = match window.get() {
        FrameWindow::Tied { hidden } if !global => Some(WindowTie { hidden }),
        FrameWindow::Tied { .. } | FrameWindow::Client(_) | FrameWindow::Unknown => None,
    };
    placed.popup_origin = popup_origin;
    placed.transform = transform.get();
    placed.x11 = x11;
    placed
}

/// Chooses the origin used to place one frame's nodes. A GTK4 menu is its own
/// override-redirect window: it can only use the uniquely matched popup origin
/// and never falls back to the owning managed window. Other frames keep the
/// ordinary X11 client state.
pub(crate) fn select_frame_origin(
    popup_frame: bool,
    frame: Option<Extents>,
    popup: impl FnOnce((i32, i32)) -> Option<(i32, i32)>,
    managed: impl FnOnce() -> Option<WindowX11State>,
) -> (Option<(i32, i32)>, Option<WindowX11State>) {
    if !popup_frame {
        return (None, managed());
    }
    let origin = frame.and_then(|f| {
        crate::tree::placement::calibrate::popup_origin(popup((f.width, f.height))?, f)
    });
    (origin, None)
}

fn apply_popup(placed: &mut Placement, popup: Option<crate::system::x11::PopupWindow>) {
    placed.popup_origin = popup.map(|popup| (popup.bounds.x, popup.bounds.y));
    placed.frame = popup.map(|popup| Extents {
        x: 0,
        y: 0,
        ..popup.bounds
    });
    placed.x11 = popup.map(|popup| WindowX11State {
        client_id: popup.id,
        hidden: false,
        client_origin: (popup.bounds.x, popup.bounds.y),
        shadow: (0, 0, 0, 0),
    });
}

#[cfg(test)]
#[path = "popup_placement_tests.rs"]
mod popup_tests;

#[cfg(test)]
#[path = "toolkit_memo_tests.rs"]
mod toolkit_memo_tests;
