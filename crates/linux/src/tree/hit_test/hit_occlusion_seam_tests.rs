use agent_desktop_core::Deadline;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, CreateWindowAux, PropMode, WindowClass};
use x11rb::wrapper::ConnectionExt as WrapperExt;

use super::*;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::x11::seam::Seam;
use crate::system::x11::stacking::types::StackingSource;
use crate::system::x11::{DisplayReader, X11Read};

const POINT: (i32, i32) = (10, 10);

fn managed(seam: &Seam) -> u32 {
    let window = seam.window(std::process::id());
    let desktop = seam.atom("_NET_WM_DESKTOP");
    seam.connection
        .change_property32(PropMode::REPLACE, window, desktop, AtomEnum::CARDINAL, &[0])
        .expect("desktop set");
    window
}

fn popup(seam: &Seam) -> u32 {
    let id = seam.connection.generate_id().expect("id");
    seam.connection
        .create_window(
            0,
            id,
            seam.root,
            0,
            0,
            50,
            40,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new().override_redirect(1),
        )
        .expect("created");
    seam.connection.map_window(id).expect("mapped");
    id
}

fn publish(seam: &Seam, stacking: &[u32]) {
    let list = seam.atom("_NET_CLIENT_LIST_STACKING");
    let clients = seam.atom("_NET_CLIENT_LIST");
    let active = seam.atom("_NET_ACTIVE_WINDOW");
    let current = seam.atom("_NET_CURRENT_DESKTOP");
    for (property, kind, values) in [
        (list, AtomEnum::WINDOW, stacking.to_vec()),
        (clients, AtomEnum::WINDOW, stacking.to_vec()),
        (active, AtomEnum::WINDOW, vec![0]),
        (current, AtomEnum::CARDINAL, vec![0]),
    ] {
        seam.connection
            .change_property32(PropMode::REPLACE, seam.root, property, kind, &values)
            .expect("property set");
    }
    seam.connection.sync().expect("synced");
}

fn cover(seam: &Seam, target: u32) -> Occlusion {
    let caps = SessionCapabilities::for_test(
        DesktopTransport::X11Native(seam.server.display.clone()),
        None,
    );
    let deadline = Deadline::after(10_000).expect("a deadline");
    let X11Read::Ready(snapshot) = DisplayReader::new(&caps).read_within(target, deadline) else {
        panic!("the stacking order is read from the display server");
    };
    occlusion(&snapshot, target, POINT)
}

#[test]
fn a_popup_above_a_managed_window_above_the_target_is_the_cover() {
    let mut seam = Seam::start();
    let target = managed(&seam);
    let above = managed(&seam);
    let over = popup(&seam);
    seam.become_manager();
    publish(&seam, &[target, above]);
    let Occlusion::CoveredBy { window, .. } = cover(&seam, target) else {
        panic!("a cover is expected");
    };
    assert_eq!(window, over);
}

#[test]
fn a_managed_window_above_a_popup_above_the_target_is_the_cover() {
    let mut seam = Seam::start();
    let target = managed(&seam);
    popup(&seam);
    let above = managed(&seam);
    seam.become_manager();
    publish(&seam, &[target, above]);
    let Occlusion::CoveredBy { window, .. } = cover(&seam, target) else {
        panic!("a cover is expected");
    };
    assert_eq!(window, above);
}
