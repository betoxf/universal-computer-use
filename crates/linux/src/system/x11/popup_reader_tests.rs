use crate::system::x11::popup_owner::{PopupOwner, matching_popup};
use crate::system::x11::protocol::PopupWindow;
use crate::tree::Extents;

#[test]
fn gtk3_menu_items_match_their_popup_origin_instead_of_the_bar_label() {
    let popup = PopupWindow {
        id: 7,
        bounds: Extents {
            x: 479,
            y: 185,
            width: 118,
            height: 54,
        },
        transient_for: Some(7),
    };
    let screen = Extents {
        x: 479,
        y: 212,
        width: 118,
        height: 27,
    };
    let local = Extents {
        x: 0,
        y: 27,
        width: 118,
        height: 27,
    };
    let decoy = PopupWindow {
        id: 8,
        bounds: Extents {
            x: 251,
            y: 51,
            ..popup.bounds
        },
        transient_for: Some(7),
    };
    let owner = PopupOwner::Client {
        id: 7,
        sole_window: true,
    };
    assert_eq!(
        matching_popup(&[decoy, popup], (screen, local), owner),
        Some(popup)
    );
    assert_eq!(matching_popup(&[decoy], (screen, local), owner), None);
    assert_eq!(
        matching_popup(&[popup, popup], (screen, local), owner),
        None
    );
    for width in [-1, 0, 117] {
        assert_eq!(
            matching_popup(&[popup], (screen, Extents { width, ..local }), owner),
            None
        );
    }
    assert_eq!(
        matching_popup(&[popup], (screen, Extents { y: 60, ..local }), owner),
        None
    );
}

#[test]
fn a_silent_popup_setup_releases_its_socket_and_reader() {
    use std::io::Read;
    use std::net::TcpListener;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use agent_desktop_core::Deadline;

    use super::super::bounded::start;

    let listener = TcpListener::bind("127.0.0.1:0").expect("private listener");
    let port = listener.local_addr().expect("address").port();
    let display = format!("127.0.0.1:{}", port - 6000);
    let (setup, received) = channel();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().expect("popup connection");
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("read timeout");
        let mut header = [0; 12];
        socket.read_exact(&mut header).expect("setup request");
        setup.send(()).expect("setup observed");
        let mut bytes = [0; 1024];
        loop {
            match socket.read(&mut bytes) {
                Ok(0) => return true,
                Ok(_) => {}
                Err(_) => return false,
            }
        }
    });
    let (ended, retired) = channel();
    let pending = start(move || {
        let answer = super::read_popup_windows(&display, 42);
        let _ = ended.send(());
        answer
    });
    received
        .recv_timeout(Duration::from_secs(5))
        .expect("popup setup started");
    let answer = pending.finish(Deadline::after(1).expect("deadline"));
    let closed = server.join().expect("silent server exited");
    retired
        .recv_timeout(Duration::from_secs(5))
        .expect("popup reader retired");
    assert_eq!(answer, None);
    assert!(closed, "popup timeout must close its setup socket");
    assert_eq!(
        start(|| 42).finish(Deadline::after(5_000).expect("deadline")),
        Some(42)
    );
}
