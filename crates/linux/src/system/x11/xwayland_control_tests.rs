use std::path::PathBuf;

use agent_desktop_core::Deadline;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, CreateWindowAux, PropMode, WindowClass};
use x11rb::wrapper::ConnectionExt as WrapperExt;

use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::x11::popup_owner::PopupOwner;
use crate::system::x11::seam::Seam;
use crate::system::x11::stacking::types::StackingSource;
use crate::system::x11::{DisplayReader, MonitorReader, X11Read};

fn deadline() -> Deadline {
    Deadline::after(10_000).expect("a deadline")
}

fn wayland_with_xwayland(seam: &Seam) -> SessionCapabilities {
    SessionCapabilities::for_test(
        DesktopTransport::Wayland(PathBuf::from("/nonexistent/wayland-0")),
        Some(&seam.server.display),
    )
}

fn wayland_without_xwayland() -> SessionCapabilities {
    SessionCapabilities::for_test(
        DesktopTransport::Wayland(PathBuf::from("/nonexistent/wayland-0")),
        None,
    )
}

fn override_redirect_popup(seam: &Seam, pid: u32) -> u32 {
    let id = seam.connection.generate_id().expect("id");
    seam.connection
        .create_window(
            0,
            id,
            seam.root,
            30,
            40,
            50,
            40,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new().override_redirect(1),
        )
        .expect("created");
    let pid_atom = seam.atom("_NET_WM_PID");
    seam.connection
        .change_property32(PropMode::REPLACE, id, pid_atom, AtomEnum::CARDINAL, &[pid])
        .expect("pid set");
    seam.connection.map_window(id).expect("mapped");
    seam.connection.flush().expect("flushed");
    id
}

fn publish_client_list(seam: &Seam, clients: &[u32]) {
    let list = seam.atom("_NET_CLIENT_LIST");
    let active = seam.atom("_NET_ACTIVE_WINDOW");
    seam.connection
        .change_property32(
            PropMode::REPLACE,
            seam.root,
            list,
            AtomEnum::WINDOW,
            clients,
        )
        .expect("list set");
    seam.connection
        .change_property32(PropMode::REPLACE, seam.root, active, AtomEnum::WINDOW, &[0])
        .expect("active set");
    seam.connection.flush().expect("flushed");
}

#[test]
fn an_xwayland_surface_on_a_wayland_desktop_is_read_through_the_x_control_endpoint() {
    let mut seam = Seam::start();
    seam.become_manager();
    let managed = seam.window(std::process::id());
    publish_client_list(&seam, &[managed]);
    let popup = override_redirect_popup(&seam, std::process::id());
    let caps = wayland_with_xwayland(&seam);
    let reader = DisplayReader::new(&caps);

    let X11Read::Ready(list) = reader.clients_within(deadline()) else {
        panic!("the client list is read from the Xwayland display");
    };
    assert!(list.clients.iter().any(|client| client.id == managed));
    let found = reader
        .popup_window(
            std::process::id(),
            (50, 40),
            PopupOwner::Unknown,
            deadline(),
        )
        .expect("the popup is read from the Xwayland display");
    assert_eq!(found.id, popup);
    assert_eq!((found.bounds.x, found.bounds.y), (30, 40));
    let monitors = MonitorReader::new(&caps).start_read().finish(deadline());
    assert!(matches!(monitors, Some(Ok(_))));
}

#[test]
fn a_wayland_desktop_without_xwayland_reads_no_x_evidence() {
    let mut seam = Seam::start();
    seam.become_manager();
    seam.window(std::process::id());
    override_redirect_popup(&seam, std::process::id());
    let caps = wayland_without_xwayland();
    let reader = DisplayReader::new(&caps);

    assert!(!matches!(
        reader.clients_within(deadline()),
        X11Read::Ready(_)
    ));
    assert_eq!(
        reader.popup_window(
            std::process::id(),
            (50, 40),
            PopupOwner::Unknown,
            deadline()
        ),
        None
    );
}
