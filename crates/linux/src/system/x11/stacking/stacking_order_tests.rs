use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, CreateWindowAux, PropMode, WindowClass};
use x11rb::wrapper::ConnectionExt as _;

use super::stacking_wire::read_stacking;
use super::{order_by_server, read_client_stack};
use crate::system::x11::X11Read;
use crate::system::x11::seam::Seam;
use crate::tree::test_support::helpers::rect;

type Geometry = (i16, i16, u16, u16);

fn create(seam: &Seam, parent: u32, (x, y, width, height): Geometry) -> u32 {
    let id = seam.connection.generate_id().expect("id");
    seam.connection
        .create_window(
            0,
            id,
            parent,
            x,
            y,
            width,
            height,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new(),
        )
        .expect("created");
    seam.connection.map_window(id).expect("mapped");
    id
}

fn decorated(seam: &Seam, frame: Geometry, inside: Geometry) -> u32 {
    let frame = create(seam, seam.root, frame);
    let client = create(seam, frame, inside);
    seam.connection
        .change_property32(
            PropMode::REPLACE,
            client,
            seam.atom("_NET_FRAME_EXTENTS"),
            AtomEnum::CARDINAL,
            &[5, 5, 29, 5],
        )
        .expect("extents set");
    client
}

fn list_clients(seam: &Seam, clients: &[u32]) {
    seam.connection
        .change_property32(
            PropMode::REPLACE,
            seam.root,
            seam.atom("_NET_CLIENT_LIST"),
            AtomEnum::WINDOW,
            clients,
        )
        .expect("client list set");
    seam.connection.flush().expect("flushed");
}

fn stacked(seam: &Seam, target: u32) -> Vec<u32> {
    let X11Read::Ready(snapshot) = read_stacking(&seam.server.display, target) else {
        panic!("a manager that lists its clients gives a stacking read");
    };
    snapshot.stack.iter().map(|window| window.id).collect()
}

#[test]
fn a_manager_that_publishes_no_stacking_list_is_ordered_by_the_server_stack() {
    let seam = Seam::start();
    seam.declare_manager();
    let lower = decorated(&seam, (40, 30, 610, 934), (5, 29, 600, 900));
    list_clients(&seam, &[lower]);
    let X11Read::Ready(snapshot) = read_stacking(&seam.server.display, lower) else {
        panic!("one listed client is a stack of one");
    };
    assert_eq!(snapshot.stack.len(), 1);
    assert_eq!(snapshot.stack[0].client, rect(45, 59, 600, 900));
    let upper = decorated(&seam, (300, 60, 610, 934), (5, 29, 600, 900));
    list_clients(&seam, &[upper, lower]);
    assert_eq!(stacked(&seam, lower), vec![lower, upper]);
    assert_eq!(stacked(&seam, upper), vec![upper]);
    assert_eq!(
        read_client_stack(
            &seam.caps(),
            agent_desktop_core::Deadline::from_duration(std::time::Duration::from_secs(2)).unwrap()
        ),
        Some(vec![lower, upper])
    );
}

#[test]
fn a_published_stacking_list_still_gives_the_order() {
    let seam = Seam::start();
    seam.declare_manager();
    let lower = decorated(&seam, (40, 30, 610, 934), (5, 29, 600, 900));
    let upper = decorated(&seam, (300, 60, 610, 934), (5, 29, 600, 900));
    list_clients(&seam, &[lower, upper]);
    seam.connection
        .change_property32(
            PropMode::REPLACE,
            seam.root,
            seam.atom("_NET_CLIENT_LIST_STACKING"),
            AtomEnum::WINDOW,
            &[upper, lower],
        )
        .expect("stacking list set");
    seam.connection.flush().expect("flushed");
    assert_eq!(stacked(&seam, upper), vec![upper, lower]);
}

#[test]
fn clients_that_share_one_root_child_have_no_server_order() {
    let seam = Seam::start();
    seam.declare_manager();
    let frame = create(&seam, seam.root, (40, 30, 610, 934));
    let first = create(&seam, frame, (5, 29, 300, 900));
    let second = create(&seam, frame, (305, 29, 300, 900));
    list_clients(&seam, &[first, second]);
    assert!(matches!(
        read_stacking(&seam.server.display, first),
        X11Read::Unavailable
    ));
}

#[test]
fn every_placement_of_up_to_three_clients_orders_by_the_server_or_refuses() {
    let siblings = [10, 11, 12, 13];
    let choices = [10, 11, 12, 13, 99];
    for count in 0..=3u32 {
        for code in 0..choices.len().pow(count) {
            let held: Vec<(u32, u32)> = (0..count)
                .map(|client| {
                    let digit = code / choices.len().pow(client) % choices.len();
                    (client, choices[digit])
                })
                .collect();
            let placeable = held.iter().all(|(_, top)| siblings.contains(top))
                && held
                    .iter()
                    .all(|(_, top)| held.iter().filter(|(_, other)| other == top).count() == 1);
            let ordered = order_by_server(&held, &siblings);
            assert_eq!(ordered.is_some(), placeable, "{held:?}");
            let Some(ordered) = ordered else { continue };
            let mut seen = ordered.clone();
            seen.sort_unstable();
            assert_eq!(seen, (0..count).collect::<Vec<_>>(), "{held:?}");
            let positions: Vec<usize> = ordered
                .iter()
                .map(|client| {
                    let top = held[*client as usize].1;
                    siblings
                        .iter()
                        .position(|sibling| *sibling == top)
                        .expect("placed")
                })
                .collect();
            assert!(
                positions.windows(2).all(|pair| pair[0] < pair[1]),
                "{held:?}"
            );
        }
    }
}
