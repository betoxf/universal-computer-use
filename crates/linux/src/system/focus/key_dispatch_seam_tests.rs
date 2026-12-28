use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixListener;
use std::process::{Child, Command, Stdio};

use agent_desktop_core::{
    Deadline, DeliverySemantics, ErrorCode, InteractionLease, InteractionPolicy, ProcessIdentity,
};
use zbus::Connection;
use zbus::connection::Builder;

use super::*;
use crate::system::focus::focus_window::seam_world::{Initial, Spec, TITLE, app};
use crate::system::process::process_facts;
use crate::system::test_support::wayland_wire::{first_round, serve_toplevels};
use crate::tree::test_support::atspi_seam::{AtspiSeam, Scene, drive};
use crate::tree::test_support::scripted_tree::{ScriptedApp, ScriptedNode};
use crate::tree::vocabulary::states::{ACTIVE, SHOWING, VISIBLE};

const PREFIX: &str = "system::focus::key_dispatch::seam_tests::";
const COMPOSITOR: &str = "wayland-0";
const SOCKET_VAR: &str = "AD_TOPLEVEL_SOCKET";
const HANDLES_VAR: &str = "AD_TOPLEVEL_HANDLES";

pub(super) fn display() -> Route {
    Route::X11(std::env::var("DISPLAY").expect("the seam sets the display"))
}

pub(super) fn process_of(scene: &Scene) -> ProcessIdentity {
    ProcessIdentity::new(
        scene.pid,
        process_facts::read(scene.pid).expect("readable").instance,
    )
}

pub(super) fn gate(
    scene: &Scene,
    route: &Route,
    window: &WindowInfo,
    exact: bool,
) -> Result<(), AdapterError> {
    let deadline = Deadline::after(10_000).expect("a deadline");
    let process = process_of(scene);
    let keys = KeyTxn { bus: &scene.bus };
    require_process(&process)?;
    require_active(&keys, route, &process, exact.then_some(window), deadline)
}

/// The gate of an app-scoped press on a session that cannot activate a window:
/// only the compositor's record can name the receiving window.
fn wayland_gate(scene: &Scene) -> Result<(), AdapterError> {
    let deadline = Deadline::after(10_000).expect("a deadline");
    let process = process_of(scene);
    let keys = KeyTxn { bus: &scene.bus };
    require_process(&process)?;
    require_active(&keys, &Route::MutterRemoteDesktop, &process, None, deadline)
}

/// A compositor of its own process. The display socket's listeners are the
/// process the listing drops as the session owner, so a compositor bound in the
/// process that serves the scripted application would leave no window at all.
struct Compositor {
    child: Child,
    _shell: Option<Connection>,
}

struct Shell;

#[zbus::interface(name = "org.gnome.Shell")]
impl Shell {
    #[zbus(property)]
    fn overview_active(&self) -> bool {
        false
    }
}

impl Drop for Compositor {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A compositor on the runtime directory's socket, listing `handles`. `None`
/// hangs up without a list, the way a compositor that cannot answer does.
fn wayland(
    handles: Option<Vec<(String, bool)>>,
) -> impl FnOnce(&AtspiSeam) -> (Compositor, Vec<(String, String)>) {
    move |seam| {
        let socket = seam.runtime_dir().join(COMPOSITOR);
        let child = Command::new(std::env::current_exe().expect("the test binary"))
            .args([
                "--exact",
                &format!("{PREFIX}scripted_compositor_on_demand"),
                "--test-threads=1",
            ])
            .env(SOCKET_VAR, &socket)
            .env(
                HANDLES_VAR,
                serde_json::to_string(&handles).expect("the handles encode"),
            )
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the scripted compositor starts");
        for _ in 0..400 {
            if socket.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let shell = handles
            .as_ref()
            .filter(|handles| handles.is_empty())
            .map(|_| {
                zbus::block_on(
                    Builder::address(seam.session_address())
                        .expect("the shell address parses")
                        .name("org.gnome.Shell")
                        .expect("the shell name is valid")
                        .serve_at("/org/gnome/Shell", Shell)
                        .expect("the shell interface registers")
                        .build(),
                )
                .expect("the shell serves the session bus")
            });
        let env = vec![
            ("WAYLAND_DISPLAY".to_owned(), COMPOSITOR.to_owned()),
            ("DISPLAY".to_owned(), String::new()),
        ];
        (
            Compositor {
                child,
                _shell: shell,
            },
            env,
        )
    }
}

/// Serves one scripted toplevel list on the socket a parent names, in a process
/// of its own so the scripted application is not the session owner.
#[test]
fn scripted_compositor_on_demand() {
    let Some(socket) = std::env::var_os(SOCKET_VAR) else {
        return;
    };
    let handles: Option<Vec<(String, bool)>> = std::env::var(HANDLES_VAR)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok());
    let listener = UnixListener::bind(socket).expect("a listening compositor");
    while let Ok((mut stream, _)) = listener.accept() {
        let Some(ref handles) = handles else {
            continue;
        };
        let mut probe = [0u8; 1];
        let peeked = unsafe {
            libc::recv(
                stream.as_raw_fd(),
                probe.as_mut_ptr().cast(),
                1,
                libc::MSG_PEEK,
            )
        };
        if peeked <= 0 {
            continue;
        }
        if handles.is_empty() {
            first_round(&mut stream, &[]);
        } else {
            serve_toplevels(&mut stream, handles);
        }
        let mut sink = [0u8; 64];
        while matches!(stream.read(&mut sink), Ok(read) if read > 0) {}
    }
}

fn run_wayland(
    test: &str,
    spec: Spec,
    handles: Option<&[(&str, bool)]>,
    check: impl FnOnce(Result<(), AdapterError>),
) {
    let mut apps = vec![app(&spec)];
    apps.extend(spec.extra_apps.clone());
    let listed = handles.map(|handles| {
        handles
            .iter()
            .map(|(title, activated)| ((*title).to_owned(), *activated))
            .collect()
    });
    drive(
        &format!("{PREFIX}{test}"),
        &apps,
        wayland(listed),
        |scene| {
            check(wayland_gate(scene));
        },
    );
}

fn refused(outcome: Result<(), AdapterError>, cause: &str) {
    let error = outcome.expect_err("the target is unproven");
    assert_eq!(cause_of(&error), Some(cause));
    assert_eq!(
        error.details.as_ref().expect("details")["check"],
        "window_active"
    );
    assert_eq!(
        error.details.as_ref().expect("details")["physical_delivery_started"],
        false
    );
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
}

pub(super) fn cause_of(error: &AdapterError) -> Option<&str> {
    error.details.as_ref()?["cause"].as_str()
}

#[test]
fn a_wayland_app_press_goes_through_when_the_compositor_names_the_target_toplevel() {
    run_wayland(
        "a_wayland_app_press_goes_through_when_the_compositor_names_the_target_toplevel",
        Spec::new(Initial::Client, &[], &[]),
        Some(&[(TITLE, true), ("Elsewhere", false)]),
        |outcome| outcome.expect("the one activated toplevel is titled like the target"),
    );
}

#[test]
fn a_frame_that_claims_active_under_another_activated_toplevel_is_refused() {
    run_wayland(
        "a_frame_that_claims_active_under_another_activated_toplevel_is_refused",
        Spec::new(Initial::Client, &[], &[]),
        Some(&[(TITLE, false), ("Elsewhere", true)]),
        |outcome| refused(outcome, "compositor_disagrees"),
    );
}

#[test]
fn a_toplevel_titled_like_the_target_beside_the_activated_one_proves_nothing() {
    run_wayland(
        "a_toplevel_titled_like_the_target_beside_the_activated_one_proves_nothing",
        Spec::new(Initial::Client, &[], &[]),
        Some(&[(TITLE, true), (TITLE, false)]),
        |outcome| refused(outcome, "compositor_disagrees"),
    );
}

#[test]
fn a_compositor_that_never_lists_a_toplevel_is_refused() {
    run_wayland(
        "a_compositor_that_never_lists_a_toplevel_is_refused",
        Spec::new(Initial::Client, &[], &[]),
        None,
        |outcome| refused(outcome, "compositor_disagrees"),
    );
}

#[test]
fn a_compositor_that_answers_registry_and_sync_without_foreign_toplevel_is_refused() {
    run_wayland(
        "a_compositor_that_answers_registry_and_sync_without_foreign_toplevel_is_refused",
        Spec::new(Initial::Client, &[], &[]),
        Some(&[]),
        |outcome| {
            let socket = std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap())
                .join(COMPOSITOR);
            assert!(matches!(
                crate::system::window::wayland_toplevels::read_path(
                    &socket,
                    Deadline::after(10_000).unwrap()
                ),
                Ok(None)
            ));
            assert_eq!(crate::system::menu::overview::overview_open(), Some(false));
            refused(outcome, "compositor_disagrees")
        },
    );
}

#[test]
fn a_second_frame_of_the_session_that_claims_active_leaves_no_focus_to_prove() {
    let mut spec = Spec::new(Initial::Client, &[], &[]);
    spec.extra_apps = vec![ScriptedApp {
        name: "peer".to_owned(),
        frames: vec![ScriptedNode::frame("Peer", &[SHOWING, VISIBLE, ACTIVE])],
    }];
    run_wayland(
        "a_second_frame_of_the_session_that_claims_active_leaves_no_focus_to_prove",
        spec,
        Some(&[(TITLE, true)]),
        |outcome| refused(outcome, "frame_not_active"),
    );
}

#[test]
fn a_headless_wayland_app_press_is_refused_before_the_process_or_the_bus_is_read() {
    drive(
        &format!(
            "{PREFIX}a_headless_wayland_app_press_is_refused_before_the_process_or_the_bus_is_read"
        ),
        &[],
        wayland(None),
        |scene| {
            let lease = InteractionLease::guarded(scene.deadline(), ()).expect("a lease");
            let gone = ProcessIdentity::new(0x7fff_fffe, "gone:1");
            let combo = KeyCombo {
                key: "n".to_owned(),
                modifiers: Vec::new(),
            };
            let error = press_key_for_app(
                &scene.bus,
                gone,
                &combo,
                InteractionPolicy::headless(),
                &lease,
            )
            .expect_err("a headless press on this session is refused");
            assert_eq!(cause_of(&error), Some("wayland_session"));
            assert_eq!(error.code, ErrorCode::ActionNotSupported);
            assert_eq!(error.disposition, DeliverySemantics::not_delivered());
            let hint = error.suggestion.as_deref().unwrap();
            assert!(hint.contains("--headed"), "{hint}");
            let window = WindowInfo {
                id: "w-1".to_owned(),
                title: TITLE.to_owned(),
                app: "app".to_owned(),
                pid: agent_desktop_core::ProcessId::new(0x7fff_fffe),
                process_instance: Some("gone:1".to_owned()),
                bounds: None,
                state: Default::default(),
            };
            let windowed = press_key_for_window(
                &scene.bus,
                &window,
                &combo,
                InteractionPolicy::headless(),
                &lease,
            )
            .expect_err("a headless window press on this session is refused");
            assert_eq!(cause_of(&windowed), Some("wayland_session"));
            assert_eq!(windowed.disposition, DeliverySemantics::not_delivered());
        },
    );
}

#[cfg(test)]
#[path = "key_dispatch_preconditions_tests.rs"]
mod preconditions_tests;
