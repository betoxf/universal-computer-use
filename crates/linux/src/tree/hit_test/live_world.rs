use agent_desktop_core::{AdapterError, Deadline};
use futures_util::future::join4;
use zbus::Connection;

use super::{Facts, HitWorld, Windowing};
use crate::system::SharedBus;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::shell::container::MENU;
use crate::system::window::surface_share::read_surface_shared;
use crate::system::x11::popup_owner::PopupOwner;
use crate::system::x11::stacking::types::StackingSource;
use crate::system::x11::{ClientList, DisplayReader, FrameFacts, X11Client, X11Read};
use crate::system::{REGISTRY_ROOT_PATH, within};
use crate::tree::hit_test::hit_descent::{BusNodes, NodeSource};
use crate::tree::live_read::live_offscreen::popup_owner;
use crate::tree::placement::calibrate::window_point;
use crate::tree::placement::transform::{Quarter, SurfaceEpoch, fitted_scale};
use crate::tree::properties::node_read::read_node_for;
use crate::tree::properties::toolkit_trust::{ToolkitKind, kind, read_toolkit};
use crate::tree::surfaces::window_extents::read_window_extents_async;
use crate::tree::vocabulary::states::{ICONIFIED, StateBits};
use crate::tree::{AtspiElement, Extents, ReadPurpose};

/// The bus and the display server behind one hit test.
pub(super) struct LiveWorld<'a> {
    nodes: BusNodes<'a>,
    popup: bool,
    popup_rect: Option<Extents>,
    native_popup: Option<crate::system::x11::PopupWindow>,
    frame: Option<AtspiElement>,
    popup_root: Option<AtspiElement>,
    bus: &'a SharedBus,
    caps: std::sync::Arc<SessionCapabilities>,
    expected: Option<SurfaceEpoch>,
}

impl<'a> LiveWorld<'a> {
    pub(super) fn new(
        connection: &'a Connection,
        bus: &'a SharedBus,
        caps: std::sync::Arc<SessionCapabilities>,
        expected: Option<SurfaceEpoch>,
        deadline: Deadline,
    ) -> Self {
        Self {
            nodes: BusNodes {
                connection,
                deadline,
                screen_origin: None,
            },
            popup: false,
            popup_rect: None,
            native_popup: None,
            frame: None,
            popup_root: None,
            bus,
            caps,
            expected,
        }
    }
}

impl HitWorld for LiveWorld<'_> {
    fn nodes(&mut self) -> &mut impl NodeSource {
        &mut self.nodes
    }

    fn facts(
        &mut self,
        target: &AtspiElement,
        frame: &AtspiElement,
    ) -> Result<Option<Facts>, AdapterError> {
        let root = AtspiElement::new(frame.bus_name(), REGISTRY_ROOT_PATH, frame.pid());
        let connection = self.nodes.connection;
        let deadline = self.nodes.deadline;
        let (screen, window, frame_node, toolkit) = within(deadline, async {
            Ok(join4(
                read_node_for(connection, target, ReadPurpose::Bounds),
                read_window_extents_async(connection, target),
                read_node_for(connection, frame, ReadPurpose::Frame),
                read_toolkit(connection, &root),
            )
            .await)
        })?;
        let (Ok((screen, _)), Some(window), Ok((frame_node, _))) = (screen, window?, frame_node)
        else {
            return Ok(None);
        };
        let (Some(screen), Some(states)) = (
            screen.extents.present().copied(),
            frame_node.traits.states.present(),
        ) else {
            return Ok(None);
        };
        let title = frame_node
            .properties
            .name
            .present()
            .cloned()
            .unwrap_or_default();
        let toolkit = toolkit?;
        self.nodes.screen_origin = if kind(&toolkit) == ToolkitKind::Qt {
            window_point((window.x, window.y), (screen.x, screen.y))
        } else {
            None
        };
        self.frame = Some(frame.clone());
        let global_position =
            crate::tree::properties::toolkit_trust::reports_global_position(&toolkit);
        self.native_popup = if target.is_menu_target() && kind(&toolkit) == ToolkitKind::Gtk3 {
            DisplayReader::new(&self.caps).popup_containing(
                target.pid(),
                (screen, window),
                popup_owner(self.bus, &self.caps, target, deadline),
                deadline,
            )
        } else if kind(&toolkit) == ToolkitKind::Qt && target.ancestry().combo_owner().is_some() {
            screen
                .x
                .checked_add(screen.width / 2)
                .zip(screen.y.checked_add(screen.height / 2))
                .and_then(|point| {
                    DisplayReader::new(&self.caps).popup_at(
                        target.pid(),
                        point,
                        popup_owner(self.bus, &self.caps, target, deadline),
                        deadline,
                    )
                })
        } else {
            None
        };
        self.popup = reads_in_popup(
            kind(&toolkit),
            frame_node.traits.role.present() == Some(&MENU),
            self.native_popup.is_some(),
        );
        self.popup_rect = if self.popup && kind(&toolkit) == ToolkitKind::Gtk4 {
            within(deadline, async {
                read_window_extents_async(connection, frame).await
            })?
        } else {
            None
        };
        if self.native_popup.is_some()
            && kind(&toolkit) == ToolkitKind::Qt
            && let Some(combo) = target.ancestry().combo_owner()
        {
            let children = within(deadline, crate::tree::list_children(connection, &combo))?;
            if let [(bus, path)] = children.as_slice() {
                self.popup_root = Some(AtspiElement::new(bus, path, target.pid()));
            } else {
                return Ok(None);
            }
        }
        Ok(Some(Facts {
            screen,
            window,
            frame: FrameFacts {
                size_identity: false,
                pid: frame.pid(),
                title,
                extents: frame_node.extents.present().copied(),
                global_position,
            },
            minimized: StateBits::new(states).has(ICONIFIED),
            toolkit,
        }))
    }

    fn windowing(&mut self, frame: &FrameFacts) -> Option<Windowing> {
        let deadline = self.nodes.deadline;
        let managed = if self.popup {
            None
        } else {
            let element = self.frame.as_ref()?;
            let (_, state) = read_surface_shared(self.bus, &self.caps, element, deadline)
                .ok()
                .flatten()?;
            Some(state)
        };
        let clients: Vec<X11Client> = match &managed {
            Some(state) if !state.clients.is_empty() => state.clients.to_vec(),
            _ => {
                let X11Read::Ready(ClientList { clients, .. }) =
                    DisplayReader::new(&self.caps).clients_within(deadline)
                else {
                    return None;
                };
                clients
            }
        };
        let xwayland = match &managed {
            Some(state) => {
                state.transport == crate::system::window::surface_state::SurfaceTransport::XWayland
            }
            None => {
                self.caps.wayland_desktop()
                    || crate::system::x11::control::xwayland_probe(&self.caps, deadline)
                        != Some(false)
            }
        };
        let (client, coordinate_origin, managed_scale) =
            if let Some(popup) = self.native_popup.filter(|_| self.popup) {
                (popup.id, Some((popup.bounds.x, popup.bounds.y)), None)
            } else if self.popup {
                let rect = self.popup_rect?;
                let popup = DisplayReader::new(&self.caps).popup_window(
                    frame.pid,
                    (rect.width, rect.height),
                    PopupOwner::Unknown,
                    deadline,
                )?;
                let origin = crate::tree::placement::calibrate::popup_origin(
                    (popup.bounds.x, popup.bounds.y),
                    rect,
                )?;
                (popup.id, Some(origin), None)
            } else {
                let state = managed.as_ref()?;
                let client = state.unique_client()?;
                let transform = state.transform();
                let scale = transform.scale_in(self.expected.as_ref());
                if let Some(popup) = self.native_popup {
                    let origin =
                        crate::system::window::frame_match::origin_of_client(&clients, client)?;
                    (popup.id, Some(origin), None)
                } else {
                    (client, None, Some(scale))
                }
            };
        match DisplayReader::new(&self.caps).read_within(client, deadline) {
            X11Read::Ready(snapshot) => {
                let scale = match managed_scale {
                    Some(scale) => scale,
                    None => popup_scale(frame, &snapshot, client),
                };
                Some(Windowing {
                    descent_root: self.popup_root.clone(),
                    coordinate_origin,
                    client,
                    snapshot,
                    clients,
                    scale,
                    xwayland,
                })
            }
            X11Read::NotX11 | X11Read::NoManager | X11Read::Unavailable => None,
        }
    }
}

/// The scale of a popup's own X window: a global-position toolkit's popup
/// is read at the display's scale, any other popup at the one quarter step
/// its frame fits.
fn popup_scale(
    frame: &FrameFacts,
    snapshot: &crate::system::x11::stacking::types::StackingSnapshot,
    client: u32,
) -> Option<Quarter> {
    let window = snapshot.stack.iter().find(|window| window.id == client)?;
    match frame.extents {
        Some(extents) if !frame.global_position => {
            let (left, top, right, bottom) = window.shadow;
            let visible = Extents {
                x: window.client.x.checked_add(left)?,
                y: window.client.y.checked_add(top)?,
                width: window.client.width.checked_sub(left)?.checked_sub(right)?,
                height: window.client.height.checked_sub(top)?.checked_sub(bottom)?,
            };
            fitted_scale(visible, extents)
        }
        _ => Some(Quarter::UNIT),
    }
}

/// Whether a target is read in a popup window of its own rather than in its
/// managed window. A GTK4 menu node is a popup surface. A GTK3 menu target is
/// in a popup when an override-redirect window of its process contains it,
/// whatever the role of the control that opened the menu; a GTK3 popover drawn
/// inside the managed window has no such window and stays in that window.
fn reads_in_popup(toolkit: ToolkitKind, frame_is_menu: bool, own_popup_window: bool) -> bool {
    match toolkit {
        ToolkitKind::Gtk4 => frame_is_menu,
        ToolkitKind::Gtk3 => own_popup_window,
        ToolkitKind::Qt | ToolkitKind::Chromium | ToolkitKind::Other => false,
    }
}

#[cfg(test)]
#[path = "live_world_tests.rs"]
mod tests;
