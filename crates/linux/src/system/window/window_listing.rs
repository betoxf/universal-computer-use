use agent_desktop_core::{AdapterError, Deadline, Rect, WindowInfo, WindowState};
use zbus::Connection;

use crate::system::bus::bus_slice::within_slice;
use crate::system::registry::registry_frames::CHILDREN_SLICE;
use crate::system::registry::registry_frames::FrameRead;
use crate::system::{ACCESSIBLE_INTERFACE, SharedBus, within};

use super::surface_mapping::{clients_of, display_hidden};
use super::surface_state::{Mapping, Placement, SurfaceState, frame_state};
use crate::system::bus::window_id;
use crate::system::registry::Registry;
use crate::system::registry::listed_window::ListedWindow;
use crate::system::registry::registry_app::RegistryApp;
use crate::system::x11::FrameFacts;
use crate::system::x11::{ClientList, X11Read};
use crate::tree::properties::toolkit_trust::reports_global_position;
use crate::tree::surfaces::top_level::{
    is_dialog_role, is_popup_menu_candidate, is_popup_menu_surface, is_top_level,
};
use crate::tree::{AtspiElement, RawNode, call, list_children};
use std::collections::HashSet;

fn listed(
    index: usize,
    app: &RegistryApp,
    node: &RawNode,
    siblings: &[RawNode],
) -> Option<ListedWindow> {
    if !is_top_level(&node.traits.interfaces) {
        return None;
    }
    let title = node.properties.name.present().cloned().unwrap_or_default();
    let id = window_id::encode(node.element.bus_name(), node.element.path())?;
    let state = frame_state(&node.traits.states);
    let global_position = reports_global_position(&app.toolkit);
    Some(ListedWindow {
        app: index,
        info: WindowInfo {
            id,
            title: title.clone(),
            app: app.name.clone(),
            pid: app.root.pid().into(),
            process_instance: Some(app.facts.instance.clone()),
            bounds: global_position
                .then(|| node.extents.present().copied().map(Rect::from))
                .flatten(),
            state: WindowState {
                is_focused: false,
                accessible: true,
                minimized: state.minimized,
                visible: state.visible,
            },
        },
        active: state.active == Some(true),
        modal: state.modal == Some(true),
        dialog: is_dialog_role(node.traits.role.present()),
        frame: FrameFacts {
            size_identity: super::frame_match::permits_size_match(
                node,
                siblings,
                &app.toolkit,
                node.extents.present().copied(),
            ),
            pid: app.root.pid(),
            title,
            extents: node.extents.present().copied(),
            global_position,
        },
        sheet: crate::tree::surfaces::is_sheet(node),
        alert: crate::tree::surfaces::is_surface(node, agent_desktop_core::SnapshotSurface::Alert),
        unshown: state.visible == Some(false) && state.minimized == Some(false),
    })
}

/// The windows among the frames read for each selected application. `apps`
/// pairs a position in the caller's list with the application, in the order
/// `frames` was read.
pub(crate) fn collect(
    apps: &[(usize, &RegistryApp)],
    frames: &[Vec<RawNode>],
) -> Vec<ListedWindow> {
    apps.iter()
        .zip(frames)
        .flat_map(|((index, app), nodes)| {
            nodes
                .iter()
                .filter_map(|node| listed(*index, app, node, nodes))
        })
        .collect()
}

async fn child_role(connection: &Connection, element: &AtspiElement) -> Option<u32> {
    call(connection, element, ACCESSIBLE_INTERFACE, "GetRole", &())
        .await
        .ok()?
        .body()
        .deserialize()
        .ok()
}

async fn popup_children(connection: &Connection, node: &RawNode) -> Option<Vec<(u32, Vec<u32>)>> {
    use crate::tree::vocabulary::role_numbers::MENU_BAR;
    let children = list_children(connection, &node.element).await.ok()?;
    let mut roles = Vec::new();
    for (bus, path) in children {
        let child = AtspiElement::new(bus, path, node.element.pid());
        let role = child_role(connection, &child).await?;
        let mut menus = Vec::new();
        if role == MENU_BAR {
            for (bus, path) in list_children(connection, &child).await.ok()? {
                let menu = AtspiElement::new(bus, path, node.element.pid());
                menus.push(child_role(connection, &menu).await?);
            }
        }
        roles.push((role, menus));
    }
    Some(roles)
}

fn exclude_popup_menus(
    nodes: &mut Vec<RawNode>,
    mut read: impl FnMut(&RawNode) -> Option<Vec<(u32, Vec<u32>)>>,
) {
    nodes.retain(|node| {
        if !is_popup_menu_candidate(node) {
            return true;
        }
        !is_popup_menu_surface(node, read(node).as_deref())
    });
}

/// Reads extra child roles only for blank showing top-levels. Failed popup
/// classification keeps the window, using the listing's original deadline.
pub(crate) fn read_frames(
    bus: &SharedBus,
    roots: &[AtspiElement],
    deadline: Deadline,
) -> Result<Vec<FrameRead>, AdapterError> {
    let mut frames = crate::system::registry::registry_frames::read_frames(bus, roots, deadline)?;
    for frame in &mut frames {
        exclude_popup_menus(&mut frame.nodes, |node| {
            let connection = bus.get(deadline).ok()?;
            within(deadline, async {
                Ok(
                    within_slice(CHILDREN_SLICE, popup_children(connection.inner(), node))
                        .await
                        .flatten(),
                )
            })
            .ok()
            .flatten()
        });
    }
    Ok(frames)
}

/// The windows of the selected applications whose process is stopped, read
/// from the display server's client list because the applications cannot be
/// asked. Each is reported as not accessible, and its id is the application's
/// bus name with the window's X11 id, unless the window was listed before the
/// stop: then it keeps that id, so a command that names it reaches the
/// process and finds it stopped.
pub(crate) fn of_stopped_apps(
    registry: &Registry,
    select: impl Fn(&RegistryApp) -> bool,
    is_stopped: impl Fn(u32, &str) -> bool,
    state: &X11Read<ClientList>,
    known_id: impl Fn(u32, &str) -> Option<String>,
) -> Vec<ListedWindow> {
    let X11Read::Ready(ClientList { clients, active }) = state else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for (index, app) in registry.apps.iter().enumerate() {
        let pid = app.root.pid();
        if app.answered || !select(app) || !is_stopped(pid, &app.facts.instance) {
            continue;
        }
        for client in clients.iter().filter(|client| client.pid == Some(pid)) {
            let path = format!("/stopped/x{:x}", client.id);
            let Some(id) = known_id(client.id, &app.facts.instance)
                .or_else(|| window_id::encode(app.root.bus_name(), &path))
            else {
                continue;
            };
            if !seen.insert(client.id) {
                continue;
            }
            found.push(ListedWindow {
                alert: false,
                app: index,
                info: WindowInfo {
                    id,
                    title: client.title.display().to_owned(),
                    app: app.name.clone(),
                    pid: pid.into(),
                    process_instance: Some(app.facts.instance.clone()),
                    bounds: client.bounds.map(Rect::from),
                    state: WindowState {
                        is_focused: false,
                        accessible: false,
                        minimized: Some(client.hidden),
                        visible: Some(!client.hidden),
                    },
                },
                active: *active == Some(client.id),
                modal: false,
                dialog: false,
                frame: FrameFacts {
                    size_identity: false,
                    pid,
                    title: client.title.display().to_owned(),
                    extents: client.bounds,
                    global_position: false,
                },
                sheet: false,
                unshown: false,
            });
        }
    }
    found
}

pub(in crate::system) const IDS_DIR: &str = "agent-desktop-window-ids";

/// Writes the states into the reported windows: a hidden client is minimized,
/// another desktop is not visible, and the rectangle is the visible one.
pub(crate) fn project(
    windows: &mut [ListedWindow],
    states: &[SurfaceState],
    native: &X11Read<ClientList>,
) {
    for (window, state) in windows.iter_mut().zip(states) {
        let ids = match &state.correlation {
            X11Read::Ready(verdict) => clients_of(verdict),
            _ => &[],
        };
        match state.placement {
            Placement::Known { visible, .. } => window.info.bounds = Some(Rect::from(visible)),
            Placement::Unknown(_) => window.info.bounds = None,
        }
        if display_hidden(ids, native) == Some(true) {
            window.info.state.minimized = Some(true);
            window.info.state.visible = Some(false);
        } else if state.mapping == Mapping::OtherDesktop {
            window.info.state.visible = Some(false);
        }
    }
}

#[cfg(test)]
#[path = "window_listing_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "window_listing_stopped_tests.rs"]
mod stopped_tests;

#[cfg(test)]
#[path = "window_listing_ids_tests.rs"]
mod ids_tests;
