use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, PropMode};
use x11rb::wrapper::ConnectionExt as WrapperExt;

use super::transient_dialogs;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::x11::seam::Seam;
use crate::tree::test_support::helpers::deadline;

fn publish_clients(seam: &Seam, clients: &[u32]) {
    seam.connection
        .change_property32(
            PropMode::REPLACE,
            seam.root,
            seam.atom("_NET_CLIENT_LIST"),
            AtomEnum::WINDOW,
            clients,
        )
        .expect("client list set");
}

fn dialog_of(seam: &Seam, parent: u32, title: &str) -> u32 {
    let dialog = seam.window(std::process::id());
    seam.connection
        .change_property32(
            PropMode::REPLACE,
            dialog,
            AtomEnum::WM_TRANSIENT_FOR,
            AtomEnum::WINDOW,
            &[parent],
        )
        .expect("transient set");
    seam.connection
        .change_property8(
            PropMode::REPLACE,
            dialog,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            title.as_bytes(),
        )
        .expect("title set");
    dialog
}

#[test]
fn a_mapped_transient_of_the_target_is_a_dialog_and_nothing_else_is() {
    let seam = Seam::start();
    let parent = seam.window(std::process::id());
    let sibling = seam.window(std::process::id());
    let dialog = dialog_of(&seam, parent, "About");
    let other = dialog_of(&seam, sibling, "Elsewhere");
    publish_clients(&seam, &[parent, sibling, dialog, other]);
    seam.connection.flush().expect("flushed");
    let wayland = SessionCapabilities::for_test(
        DesktopTransport::Wayland("/run/user/1000/wayland-0".into()),
        Some(&seam.server.display),
    );
    assert_eq!(
        transient_dialogs(&seam.caps(), parent, deadline(5_000)),
        [(dialog, "About".to_owned())]
    );
    assert_eq!(
        transient_dialogs(&wayland, parent, deadline(5_000)),
        [(dialog, "About".to_owned())]
    );
    assert!(transient_dialogs(&seam.caps(), dialog, deadline(5_000)).is_empty());
}

#[test]
fn an_unmapped_transient_is_no_blocker() {
    let seam = Seam::start();
    let parent = seam.window(std::process::id());
    let dialog = dialog_of(&seam, parent, "About");
    publish_clients(&seam, &[parent, dialog]);
    seam.connection.unmap_window(dialog).expect("unmapped");
    seam.connection.flush().expect("flushed");
    assert!(transient_dialogs(&seam.caps(), parent, deadline(5_000)).is_empty());
}
