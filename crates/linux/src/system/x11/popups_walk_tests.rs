use std::collections::HashSet;

use agent_desktop_core::Deadline;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    AtomEnum, ConnectionExt, CreateWindowAux, MapState, PropMode, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as WrapperExt;

use super::*;
use crate::system::x11::seam::Seam;

fn child(
    connection: &RustConnection,
    parent: u32,
    override_redirect: bool,
    menu_type: Option<u32>,
) -> u32 {
    let id = connection.generate_id().expect("id");
    connection
        .create_window(
            0,
            id,
            parent,
            0,
            0,
            50,
            40,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new().override_redirect(u32::from(override_redirect)),
        )
        .expect("created");
    if let Some(kind) = menu_type {
        let name = connection
            .intern_atom(false, b"_NET_WM_WINDOW_TYPE")
            .expect("sent")
            .reply()
            .expect("interned")
            .atom;
        connection
            .change_property32(PropMode::REPLACE, id, name, AtomEnum::ATOM, &[kind])
            .expect("type set");
    }
    connection.map_window(id).expect("mapped");
    connection.flush().expect("flushed");
    id
}

fn serial_reference(
    connection: &RustConnection,
    root: u32,
    pid: u32,
    managed: &HashSet<u32>,
    menu_kinds: &[u32],
    type_atom: u32,
) -> Option<Vec<u32>> {
    let mut menus = Vec::new();
    let mut pending = vec![(root, false)];
    let mut seen = HashSet::new();
    while let Some((window, ancestor)) = pending.pop() {
        seen.insert(window);
        let mut covered = ancestor || managed.contains(&window);
        if window != root {
            let attributes = connection
                .get_window_attributes(window)
                .ok()?
                .reply()
                .ok()?;
            if attributes.class == WindowClass::INPUT_OUTPUT
                && attributes.map_state == MapState::VIEWABLE
                && crate::system::x11::protocol::pid(connection, window)? == pid
            {
                if !managed.contains(&window) {
                    let kind = property(connection, window, type_atom, AtomEnum::ATOM, 8)?;
                    let kinds = longs(kind.format, &kind.value, kind.bytes_after)?;
                    if attributes.override_redirect
                        && kinds.first().is_some_and(|kind| menu_kinds.contains(kind))
                    {
                        menus.push(window);
                        covered = true;
                    } else if attributes.override_redirect || !covered || !kinds.is_empty() {
                        return None;
                    }
                } else if attributes.override_redirect {
                    return None;
                }
            }
        }
        let children = connection.query_tree(window).ok()?.reply().ok()?.children;
        pending.extend(children.into_iter().map(|child| (child, covered)));
    }
    managed.is_subset(&seen).then_some({
        menus.sort_unstable();
        menus
    })
}

struct Tree {
    seam: Seam,
    second: RustConnection,
    managed: Vec<u32>,
    menus: Vec<u32>,
}

fn tree() -> Tree {
    let seam = Seam::start();
    let (second, screen) = crate::system::x11::connect(&seam.server.display).expect("connects");
    let second_root = second.setup().roots[screen].root;
    let menu_kind = seam.atom("_NET_WM_WINDOW_TYPE_MENU");
    let first = seam.window(std::process::id());
    let level_two = child(&seam.connection, first, false, None);
    let level_three = child(&seam.connection, level_two, false, None);
    child(&seam.connection, level_three, false, None);
    let other = child(&second, second_root, false, None);
    let other_child = child(&second, other, false, None);
    child(&second, other_child, false, None);
    let menu = child(&second, second_root, true, Some(menu_kind));
    let nested_menu = child(&seam.connection, menu, true, Some(menu_kind));
    Tree {
        seam,
        second,
        managed: vec![first, other],
        menus: {
            let mut menus = vec![menu, nested_menu];
            menus.sort_unstable();
            menus
        },
    }
}

fn deadline() -> Deadline {
    Deadline::after(10_000).expect("a deadline")
}

#[test]
fn the_batched_walk_finds_the_same_menus_and_owners_as_a_serial_walk_over_a_deep_tree_of_two_clients()
 {
    let world = tree();
    world.second.sync().expect("synced");
    let caps = world.seam.caps();
    let pid = std::process::id();
    let menu_kinds: Vec<u32> = [
        "_NET_WM_WINDOW_TYPE_MENU",
        "_NET_WM_WINDOW_TYPE_DROPDOWN_MENU",
        "_NET_WM_WINDOW_TYPE_POPUP_MENU",
    ]
    .iter()
    .map(|name| world.seam.atom(name))
    .collect();
    let type_atom = world.seam.atom("_NET_WM_WINDOW_TYPE");
    let managed: HashSet<u32> = world.managed.iter().copied().collect();
    let reference = serial_reference(
        &world.seam.connection,
        world.seam.root,
        pid,
        &managed,
        &menu_kinds,
        type_atom,
    )
    .expect("the serial walk accounts for every window");
    assert_eq!(reference, world.menus);
    let NativePopulation::Complete { menus } =
        read_native_population(&caps, pid, world.managed.clone(), deadline())
    else {
        panic!("the batched walk proves the population");
    };
    let mut found: Vec<u32> = menus.iter().map(|menu| menu.id).collect();
    found.sort_unstable();
    assert_eq!(found, reference);
    assert!(menus.iter().all(|menu| menu.pid == Some(pid)));
}

#[test]
fn a_viewable_window_of_the_process_that_no_client_covers_leaves_the_population_unproven() {
    let world = tree();
    child(&world.seam.connection, world.seam.root, false, None);
    world.seam.connection.sync().expect("synced");
    let caps = world.seam.caps();
    assert_eq!(
        read_native_population(&caps, std::process::id(), world.managed.clone(), deadline()),
        NativePopulation::Unproven
    );
}
