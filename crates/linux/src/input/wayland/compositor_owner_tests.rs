use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

use agent_desktop_core::{Deadline, DeliverySemantics, ErrorCode};

use crate::input::keyboard::keysym_step::KeysymStep;
use crate::input::wayland::edge_send::{end_input_session, send_chunks};
use crate::input::wayland::mutter_peer::{Script, serve};
use crate::tree::test_support::atspi_seam::{AtspiSeam, Scene, drive, in_child};

const TEST: &str = "input::wayland::compositor_owner::tests::";

type Listener = Box<dyn std::any::Any>;

struct Reaped(Child);

impl Drop for Reaped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn listen_in_another_process(path: &std::path::Path) -> Listener {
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
    Box::new(Reaped(child))
}

fn tap() -> Vec<KeysymStep> {
    [true, false]
        .map(|down| KeysymStep { keysym: 0x61, down })
        .to_vec()
}

fn live() -> Deadline {
    Deadline::after(10_000).expect("a deadline")
}

/// Serves the scripted input service from this process, makes `listen` serve
/// the Wayland socket, and runs `check` in a child whose session names that
/// socket. Returns the calls the service saw.
fn run(
    name: &str,
    listen: impl FnOnce(&std::path::Path) -> Listener,
    check: impl FnOnce(),
) -> Vec<String> {
    let served: Arc<Mutex<Option<Arc<Script>>>> = Arc::default();
    let slot = Arc::clone(&served);
    drive(
        &format!("{TEST}{name}"),
        &[],
        move |seam: &AtspiSeam| {
            let script = Script::watching(seam.runtime_dir().join("agent-desktop-input"));
            let peer = serve(seam.session_address(), &script);
            *slot.lock().expect("slot") = Some(script);
            let socket: PathBuf = seam.runtime_dir().join("wayland-test");
            let listener = listen(&socket);
            let display = ("WAYLAND_DISPLAY".to_owned(), socket.display().to_string());
            ((peer, listener), vec![display])
        },
        |_| check(),
    );
    if in_child() {
        return Vec::new();
    }
    let script = served.lock().expect("slot").clone().expect("served");
    script.calls()
}

#[test]
fn keys_reach_an_input_service_owned_by_the_compositor() {
    let calls = run(
        "keys_reach_an_input_service_owned_by_the_compositor",
        |socket| Box::new(UnixListener::bind(socket).expect("the compositor listens")),
        || {
            send_chunks(&[tap()], &mut || Ok(()), live()).expect("the keys are sent");
            end_input_session();
        },
    );
    if !in_child() {
        assert!(calls.contains(&"key:61:down".to_owned()), "{calls:?}");
    }
}

#[test]
fn no_call_reaches_an_input_service_owned_by_a_process_other_than_the_compositor() {
    let calls = run(
        "no_call_reaches_an_input_service_owned_by_a_process_other_than_the_compositor",
        listen_in_another_process,
        || {
            let error = send_chunks(&[tap()], &mut || Ok(()), live())
                .expect_err("an impostor owner is refused");
            assert_eq!(error.code, ErrorCode::ActionNotSupported);
            assert_eq!(error.disposition, DeliverySemantics::not_delivered());
            let details = error.details.expect("details");
            assert_eq!(details["cause"], "input_service_not_compositor");
            assert_eq!(details["physical_delivery_started"], false);
        },
    );
    if !in_child() {
        assert!(calls.is_empty(), "{calls:?}");
    }
}

fn listen_abstract_alias(path: &std::path::Path) -> Listener {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::SocketAddr;
    let name = path.to_str().expect("utf8 path").as_bytes().to_vec();
    Box::new(
        UnixListener::bind_addr(&SocketAddr::from_abstract_name(&name).expect("an abstract name"))
            .expect("the alias binds"),
    )
}

#[test]
fn no_call_reaches_an_input_service_named_by_an_abstract_alias_of_the_compositor_socket() {
    let calls = run(
        "no_call_reaches_an_input_service_named_by_an_abstract_alias_of_the_compositor_socket",
        listen_abstract_alias,
        || {
            let error = send_chunks(&[tap()], &mut || Ok(()), live())
                .expect_err("a session proven only by an abstract name has no compositor");
            assert_eq!(error.code, ErrorCode::ActionNotSupported);
            assert_eq!(error.disposition, DeliverySemantics::not_delivered());
            let details = error.details.expect("details");
            assert_eq!(details["cause"], "input_service_not_compositor");
            assert_eq!(details["physical_delivery_started"], false);
        },
    );
    if !in_child() {
        assert!(calls.is_empty(), "{calls:?}");
    }
}

const SERVICE: &str = "org.gnome.Mutter.RemoteDesktop";

fn bus_daemon_call<B>(
    connection: &zbus::blocking::Connection,
    member: &str,
    body: &B,
) -> zbus::Message
where
    B: zbus::export::serde::Serialize + zbus::zvariant::DynamicType,
{
    connection
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            member,
            body,
        )
        .expect("the bus daemon answers")
}

#[test]
fn a_name_that_is_only_activatable_is_refused_without_being_started() {
    drive(
        &format!("{TEST}a_name_that_is_only_activatable_is_refused_without_being_started"),
        &[],
        |seam: &AtspiSeam| {
            let started = seam.runtime_dir().join("started");
            let services = seam.runtime_dir().with_file_name("services");
            std::fs::write(
                services.join(format!("{SERVICE}.service")),
                format!(
                    "[D-BUS Service]\nName={SERVICE}\nExec=/bin/sh -c 'echo started > {}'\n",
                    started.display()
                ),
            )
            .expect("a user service file names the input service");
            let bus = zbus::blocking::connection::Builder::address(seam.session_address())
                .expect("the session address parses")
                .build()
                .expect("the session bus");
            bus_daemon_call(&bus, "ReloadConfig", &());
            (
                (),
                vec![("AD_STARTED".to_owned(), started.display().to_string())],
            )
        },
        |scene: &Scene| {
            let bus = zbus::blocking::Connection::session().expect("the session bus");
            let activatable: Vec<String> = bus_daemon_call(&bus, "ListActivatableNames", &())
                .body()
                .deserialize()
                .expect("names");
            assert!(activatable.iter().any(|name| name == SERVICE));
            let error = send_chunks(&[tap()], &mut || Ok(()), live())
                .expect_err("a name with no live owner is refused");
            assert_eq!(error.disposition, DeliverySemantics::not_delivered());
            assert!(!std::path::Path::new(&scene.variable("AD_STARTED")).exists());
        },
    );
}
