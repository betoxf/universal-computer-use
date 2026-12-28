use super::popup_owner::{PopupOwner, matching_popup, owned_among, scaled_popup};
use super::protocol::PopupWindow;
use super::protocol::{atoms, longs, open, property, route, x11_display};
use super::reader::{DisplayReader, atom, cardinals};
use super::stacking::{bounded, capped};
use super::{X11Client, X11Read};
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::tree::Extents;
use agent_desktop_core::Deadline;
use std::collections::{HashMap, HashSet};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, GetPropertyReply, MapState, WindowClass};
use x11rb::rust_connection::RustConnection;

impl DisplayReader<'_> {
    pub(crate) fn popup_origin(
        &self,
        pid: u32,
        size: (i32, i32),
        owner: PopupOwner,
        caller: Deadline,
    ) -> Option<(i32, i32)> {
        self.popup_window(pid, size, owner, caller)
            .map(|window| (window.bounds.x, window.bounds.y))
    }

    /// Whether the owner's one popup is drawn at a scale other than the
    /// logical one the accessible frame describes.
    pub(crate) fn popup_is_scaled(
        &self,
        pid: u32,
        size: (i32, i32),
        owner: PopupOwner,
        caller: Deadline,
    ) -> bool {
        self.with_popups((pid, caller), false, move |popups| {
            scaled_popup(&popups, size, owner)
        })
    }

    pub(crate) fn popup_window(
        &self,
        pid: u32,
        size: (i32, i32),
        owner: PopupOwner,
        caller: Deadline,
    ) -> Option<PopupWindow> {
        self.with_popups((pid, caller), None, move |popups| {
            owned_among(&popups, owner, |popup| {
                (popup.bounds.width, popup.bounds.height) == size
            })
        })
    }

    pub(crate) fn popup_at(
        &self,
        pid: u32,
        point: (i32, i32),
        owner: PopupOwner,
        caller: Deadline,
    ) -> Option<PopupWindow> {
        self.with_popups((pid, caller), None, move |popups| {
            owned_among(&popups, owner, |popup| {
                crate::tree::placement::extents::admits(popup.bounds, point)
            })
        })
    }

    pub(crate) fn popup_containing(
        &self,
        pid: u32,
        (screen, window): (Extents, Extents),
        owner: PopupOwner,
        caller: Deadline,
    ) -> Option<PopupWindow> {
        self.with_popups((pid, caller), None, move |popups| {
            matching_popup(&popups, (screen, window), owner)
        })
    }

    fn with_popups<T: Clone + Send + 'static>(
        &self,
        (pid, caller): (u32, Deadline),
        unread: T,
        pick: impl FnOnce(Vec<PopupWindow>) -> T + Send + 'static,
    ) -> T {
        let Some(deadline) = capped(caller) else {
            return unread;
        };
        let Some(display) = x11_display(self.caps) else {
            return unread;
        };
        let timed_out = unread.clone();
        bounded(deadline, timed_out, move || {
            read_popup_windows(&display, pid).map_or(unread, pick)
        })
    }
}

fn read_popup_windows(display: &str, pid: u32) -> Option<Vec<PopupWindow>> {
    let (connection, root) = open(display)?;
    let pid_atom = atom(&connection, b"_NET_WM_PID")?;
    let windows = connection.query_tree(root).ok()?.reply().ok()?.children;
    let mut popups = Vec::new();
    for window in windows {
        let attributes = connection
            .get_window_attributes(window)
            .ok()?
            .reply()
            .ok()?;
        if !attributes.override_redirect || attributes.map_state != MapState::VIEWABLE {
            continue;
        }
        let owner = cardinals(property(
            &connection,
            window,
            pid_atom,
            AtomEnum::CARDINAL,
            1,
        ))
        .and_then(|values| values.first().copied());
        let geometry = connection.get_geometry(window).ok()?.reply().ok()?;
        let rect = Extents {
            x: 0,
            y: 0,
            width: i32::from(geometry.width),
            height: i32::from(geometry.height),
        };
        if owner != Some(pid) {
            continue;
        }
        let origin = connection
            .translate_coordinates(window, root, 0, 0)
            .ok()?
            .reply()
            .ok()?;
        let transient_for = cardinals(property(
            &connection,
            window,
            AtomEnum::WM_TRANSIENT_FOR.into(),
            AtomEnum::WINDOW,
            1,
        ))
        .and_then(|values| values.first().copied())
        .filter(|client| *client != 0);
        popups.push(PopupWindow {
            id: window,
            transient_for,
            bounds: Extents {
                x: i32::from(origin.dst_x),
                y: i32::from(origin.dst_y),
                ..rect
            },
        });
    }
    Some(popups)
}

#[cfg(test)]
#[path = "popup_reader_tests.rs"]
mod popup_tests;

#[derive(Debug, Clone)]
pub(crate) struct MenuExport {
    pub(crate) bus_name: String,
    pub(crate) application_path: String,
    pub(crate) window_path: String,
    pub(crate) menubar_path: String,
}

pub(crate) fn read_menu_export(
    caps: &SessionCapabilities,
    client: u32,
    expected_pid: u32,
    deadline: Deadline,
) -> Option<MenuExport> {
    route(caps, deadline, move |display| {
        read_export(&display, client, expected_pid).map_or(X11Read::Unavailable, X11Read::Ready)
    })
    .ready()
}

fn read_export(display: &str, client: u32, expected_pid: u32) -> Option<MenuExport> {
    let (connection, _) = open(display)?;
    let named = atoms(
        &connection,
        &[
            b"_NET_WM_PID",
            b"UTF8_STRING",
            b"_GTK_UNIQUE_BUS_NAME",
            b"_GTK_APPLICATION_OBJECT_PATH",
            b"_GTK_WINDOW_OBJECT_PATH",
            b"_GTK_MENUBAR_OBJECT_PATH",
        ],
    )?;
    let [pid, utf8, bus, application, window, menubar] = named.as_slice() else {
        return None;
    };
    let pid_cookie = connection
        .get_property(false, client, *pid, AtomEnum::CARDINAL, 0, 1)
        .ok()?;
    let cookies = [bus, application, window, menubar]
        .into_iter()
        .map(|name| {
            connection
                .get_property(false, client, *name, *utf8, 0, 1_024)
                .ok()
        })
        .collect::<Option<Vec<_>>>()?;
    let reply = pid_cookie.reply().ok()?;
    if reply.type_ != u32::from(AtomEnum::CARDINAL)
        || longs(reply.format, &reply.value, reply.bytes_after)? != [expected_pid]
    {
        return None;
    }
    let values = cookies
        .into_iter()
        .map(|cookie| text(cookie.reply().ok()?, *utf8))
        .collect::<Option<Vec<_>>>()?;
    decode(<[String; 4]>::try_from(values).ok()?)
}

fn decode(
    [bus_name, application_path, window_path, menubar_path]: [String; 4],
) -> Option<MenuExport> {
    zbus::names::UniqueName::try_from(bus_name.as_str()).ok()?;
    for path in [&application_path, &window_path, &menubar_path] {
        zbus::zvariant::ObjectPath::try_from(path.as_str()).ok()?;
    }
    Some(MenuExport {
        bus_name,
        application_path,
        window_path,
        menubar_path,
    })
}

fn text(reply: GetPropertyReply, utf8: u32) -> Option<String> {
    if reply.type_ != utf8
        || reply.format != 8
        || reply.bytes_after != 0
        || reply.value.is_empty()
        || reply.value.len() > 4_096
    {
        return None;
    }
    String::from_utf8(reply.value).ok()
}

#[cfg(test)]
#[path = "menu_export_tests.rs"]
mod menu_export_tests;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NativePopulation {
    Complete { menus: Vec<X11Client> },
    Unproven,
}

/// The process of the X client that owns `window`. Every window of one client
/// has the same owner, so one query answers for all of them.
fn client_pid(
    connection: &RustConnection,
    owners: &mut HashMap<u32, Option<u32>>,
    window: u32,
) -> Option<u32> {
    let client = window & !connection.setup().resource_id_mask;
    *owners
        .entry(client)
        .or_insert_with(|| super::protocol::pid(connection, window))
}

/// Accounts for every visible native surface. Typed menu windows are kept
/// separately from managed clients; an unknown surface invalidates the read.
pub(crate) fn read_native_population(
    caps: &SessionCapabilities,
    pid: u32,
    clients: Vec<u32>,
    deadline: Deadline,
) -> NativePopulation {
    route(caps, deadline, move |display| {
        let read = || {
            let (connection, root) = open(&display)?;
            let managed: HashSet<_> = clients.into_iter().collect();
            let mut owners = HashMap::new();
            for client in &managed {
                if client_pid(&connection, &mut owners, *client)? != pid {
                    return None;
                }
            }
            let names = atoms(
                &connection,
                &[
                    b"_NET_WM_WINDOW_TYPE",
                    b"_NET_WM_WINDOW_TYPE_MENU",
                    b"_NET_WM_WINDOW_TYPE_DROPDOWN_MENU",
                    b"_NET_WM_WINDOW_TYPE_POPUP_MENU",
                ],
            )?;
            let mut menus = Vec::new();
            let mut wave = vec![(root, false)];
            let mut seen = HashSet::new();
            while !wave.is_empty() {
                let mut asked = Vec::with_capacity(wave.len());
                for (window, ancestor) in wave.drain(..) {
                    if !seen.insert(window) || seen.len() > 4_096 {
                        return None;
                    }
                    let attributes = if window == root {
                        None
                    } else {
                        Some(connection.get_window_attributes(window).ok()?)
                    };
                    let children = connection.query_tree(window).ok()?;
                    asked.push((window, ancestor, attributes, children));
                }
                for (window, ancestor, attributes, children) in asked {
                    let mut covered = ancestor || managed.contains(&window);
                    if let Some(attributes) = attributes {
                        let attributes = attributes.reply().ok()?;
                        if attributes.class == WindowClass::INPUT_OUTPUT
                            && attributes.map_state == MapState::VIEWABLE
                            && client_pid(&connection, &mut owners, window)? == pid
                        {
                            if !managed.contains(&window) {
                                let kind =
                                    property(&connection, window, names[0], AtomEnum::ATOM, 8)?;
                                let kinds = longs(kind.format, &kind.value, kind.bytes_after)?;
                                if attributes.override_redirect
                                    && kinds.first().is_some_and(|kind| names[1..].contains(kind))
                                {
                                    menus.push(X11Client {
                                        id: window,
                                        pid: Some(pid),
                                        title: Default::default(),
                                        bounds: Some(super::reader::bounds(
                                            &connection,
                                            root,
                                            window,
                                        )?),
                                        extents: None,
                                        hidden: false,
                                        shadow: (0, 0, 0, 0),
                                    });
                                    covered = true;
                                } else if attributes.override_redirect
                                    || !covered
                                    || !kinds.is_empty()
                                {
                                    return None;
                                }
                            } else if attributes.override_redirect {
                                return None;
                            }
                        }
                    }
                    let children = children.reply().ok()?.children;
                    wave.extend(children.into_iter().map(|child| (child, covered)));
                }
            }
            managed.is_subset(&seen).then_some(menus)
        };
        read().map_or(X11Read::Unavailable, X11Read::Ready)
    })
    .ready()
    .map_or(NativePopulation::Unproven, |menus| {
        NativePopulation::Complete { menus }
    })
}

#[cfg(test)]
#[path = "popups_walk_tests.rs"]
mod walk_tests;

#[cfg(test)]
#[path = "xwayland_control_tests.rs"]
mod xwayland_control_tests;
