use std::io::{BufRead, BufReader, Read};
use std::os::fd::OwnedFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};

use agent_desktop_core::{Deadline, DeliverySemantics, ErrorCode};

use super::{BusPortal, verify_eis_peer_for};
use crate::system::display::display_error::DisplayCause;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::test_support::scratch_dir::ScratchDir;
use crate::tree::test_support::atspi_seam::{AtspiSeam, Scene, drive};

const TEST: &str = "input::wayland::eis_transport::tests::";

fn live() -> Deadline {
    Deadline::after(10_000).expect("a deadline")
}

fn wayland(socket: &Path) -> SessionCapabilities {
    SessionCapabilities::for_test(DesktopTransport::Wayland(socket.to_path_buf()), None)
}

struct Reaped(Child);

impl Drop for Reaped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn listen_in_another_process(path: &Path) -> Reaped {
    let mut child = Command::new("dbus-daemon")
        .args(["--session", "--nofork", "--print-address=1"])
        .arg(format!("--address=unix:path={}", path.display()))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("another process listens");
    let mut address = String::new();
    BufReader::new(child.stdout.take().expect("the address pipe"))
        .read_line(&mut address)
        .expect("the listener reports its address");
    Reaped(child)
}

fn refused(error: &agent_desktop_core::AdapterError) {
    assert_eq!(error.code, ErrorCode::ActionNotSupported, "{error:?}");
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    let details = error.details.as_ref().expect("details");
    assert_eq!(details["cause"], "input_service_not_compositor");
    assert_eq!(details["backend"], "org.freedesktop.portal.RemoteDesktop");
    assert_eq!(details["physical_delivery_started"], false);
}

#[test]
fn an_eis_socket_from_a_non_compositor_peer_is_refused_before_handshake() {
    drive(
        &format!("{TEST}an_eis_socket_from_a_non_compositor_peer_is_refused_before_handshake"),
        &[],
        |seam: &AtspiSeam| {
            let socket = seam.runtime_dir().join("wayland-eis");
            let listener = listen_in_another_process(&socket);
            (
                listener,
                vec![("WAYLAND_DISPLAY".to_owned(), socket.display().to_string())],
            )
        },
        |scene: &Scene| {
            let caps = wayland(Path::new(&scene.variable("WAYLAND_DISPLAY")));
            let (client, mut server) = UnixStream::pair().expect("a socket pair");
            let fd = OwnedFd::from(client);
            let error = verify_eis_peer_for(&fd, &caps, live())
                .expect_err("a peer that is not the compositor is refused");
            refused(&error);
            assert_eq!(
                error.details.expect("details")["owner_pid"],
                std::process::id()
            );
            server.set_nonblocking(true).expect("nonblocking");
            let mut byte = [0u8; 1];
            match server.read(&mut byte) {
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                other => panic!("the refused peer received {other:?}"),
            }
        },
    );
}

#[test]
fn an_eis_socket_from_the_compositor_peer_is_accepted() {
    let dir = ScratchDir::new("eis-peer-compositor");
    let socket = dir.join("wayland-0");
    let _listener = UnixListener::bind(&socket).expect("this process serves the session");
    let caps = wayland(&socket);
    let (client, _server) = UnixStream::pair().expect("a socket pair");
    let fd = OwnedFd::from(client);
    verify_eis_peer_for(&fd, &caps, live()).expect("the compositor's own peer is accepted");
}

#[cfg(target_os = "linux")]
#[test]
fn an_eis_peer_that_only_squats_an_abstract_alias_is_refused() {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::SocketAddr;
    let dir = ScratchDir::new("eis-peer-alias");
    let socket = dir.join("wayland-0");
    let name = socket.to_str().expect("utf8 path").as_bytes().to_vec();
    let _alias =
        UnixListener::bind_addr(&SocketAddr::from_abstract_name(&name).expect("an abstract name"))
            .expect("the alias binds");
    let caps = wayland(&socket);
    let (client, mut server) = UnixStream::pair().expect("a socket pair");
    let fd = OwnedFd::from(client);
    let error = verify_eis_peer_for(&fd, &caps, live())
        .expect_err("a peer that only squats the display name is refused");
    refused(&error);
    assert_eq!(
        error.details.expect("details")["owner_pid"],
        std::process::id()
    );
    server.set_nonblocking(true).expect("nonblocking");
    let mut byte = [0u8; 1];
    match server.read(&mut byte) {
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
        other => panic!("the refused peer received {other:?}"),
    }
}

#[test]
fn an_eis_socket_without_a_wayland_display_fails_closed() {
    let caps =
        SessionCapabilities::for_test(DesktopTransport::BusOnly(DisplayCause::NotConfigured), None);
    let (client, _server) = UnixStream::pair().expect("a socket pair");
    let fd = OwnedFd::from(client);
    let error = verify_eis_peer_for(&fd, &caps, live())
        .expect_err("a session with no Wayland display has no compositor peer");
    refused(&error);
    assert!(
        error.details.expect("details").get("owner_pid").is_none(),
        "no peer is named when the session has no compositor"
    );
}

#[test]
fn a_portal_call_without_a_pinned_session_owner_is_refused() {
    let dir = ScratchDir::new("eis-portal-unpinned");
    let socket = dir.join("bus");
    let _bus = listen_in_another_process(&socket);
    let address = format!("unix:path={}", socket.display());
    let connection = zbus::block_on(
        zbus::connection::Builder::address(address.as_str())
            .expect("the address parses")
            .build(),
    )
    .expect("a client connects to the session bus");
    let mut portal = BusPortal::over(connection);
    let error = portal
        .connect_to_eis(live())
        .expect_err("a portal with no pinned owner refuses");
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert_eq!(error.code, ErrorCode::ActionFailed);
}
