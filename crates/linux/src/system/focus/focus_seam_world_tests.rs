use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use agent_desktop_core::Deadline;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, PropMode};
use x11rb::wrapper::ConnectionExt as WrapperExt;

use super::seam_manager::*;
use super::*;
use crate::system::display::session_capabilities::DesktopTransport;
use crate::system::window::surface_read::read_surface;
use crate::system::x11::seam::Seam;
use crate::tree::test_support::atspi_seam::{AtspiSeam, Scene, drive};
use crate::tree::test_support::scripted_tree::{ScriptedApp, ScriptedNode};
use crate::tree::vocabulary::states::{ACTIVE, SHOWING, VISIBLE};

pub(in crate::system::focus) const PREFIX: &str = "system::focus::focus_window::seam_tests::";
pub(in crate::system::focus) const TITLE: &str = "Focus target";
pub(in crate::system::focus) const DISPLAY: &str = "AD_FOCUS_DISPLAY";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::system::focus) enum Initial {
    Client,
    Other,
}

#[derive(Clone)]
pub(in crate::system::focus) struct Spec {
    pub(in crate::system::focus) initial: Initial,
    pub(in crate::system::focus) steps: Vec<Step>,
    pub(in crate::system::focus) desktop: Option<u32>,
    pub(in crate::system::focus) hidden: bool,
    pub(in crate::system::focus) states: Vec<u32>,
    pub(in crate::system::focus) extra: Vec<ScriptedNode>,
    pub(in crate::system::focus) extra_apps: Vec<ScriptedApp>,
    pub(in crate::system::focus) blocker: bool,
    pub(in crate::system::focus) menu: bool,
    pub(in crate::system::focus) stacking_unreadable: bool,
    pub(in crate::system::focus) log: Vec<&'static str>,
}

impl Spec {
    pub(in crate::system::focus) fn new(
        initial: Initial,
        steps: &[Step],
        log: &[&'static str],
    ) -> Self {
        Self {
            initial,
            steps: steps.to_vec(),
            desktop: None,
            hidden: false,
            states: vec![SHOWING, VISIBLE, ACTIVE],
            extra: Vec::new(),
            extra_apps: Vec::new(),
            blocker: false,
            menu: false,
            stacking_unreadable: false,
            log: log.to_vec(),
        }
    }
}

pub(in crate::system::focus) struct Held {
    _seam: Seam,
    manager: Manager,
    expected: Vec<&'static str>,
}

impl Held {
    pub(in crate::system::focus) fn display(&self) -> &str {
        &self._seam.server.display
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        std::thread::sleep(Duration::from_millis(200));
        self.manager.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.manager.handle.take() {
            let _ = handle.join();
        }
        if !std::thread::panicking() {
            let seen = self.manager.log.lock().expect("log").clone();
            assert_eq!(seen, self.expected, "the window manager's log");
        }
    }
}

pub(in crate::system::focus) fn app(spec: &Spec) -> ScriptedApp {
    let mut frame = ScriptedNode::frame(TITLE, &spec.states).at((0, 0, 200, 150));
    if spec.menu {
        let mut item = ScriptedNode::frame("Open", &[SHOWING, VISIBLE]);
        item.role = 35;
        let mut menu = ScriptedNode::frame("File", &[SHOWING, VISIBLE]);
        menu.role = 33;
        menu.children = vec![item];
        frame.children = vec![menu];
    }
    let mut frames = vec![frame];
    frames.extend(spec.extra.clone());
    ScriptedApp {
        name: "focus-app".to_owned(),
        frames,
    }
}

pub(in crate::system::focus) fn set_title(seam: &Seam, window: u32, title: &str) {
    seam.connection
        .change_property8(
            PropMode::REPLACE,
            window,
            seam.atom("_NET_WM_NAME"),
            seam.atom("UTF8_STRING"),
            title.as_bytes(),
        )
        .expect("title");
}

pub(in crate::system::focus) fn world(
    spec: Spec,
) -> impl FnOnce(&AtspiSeam) -> (Held, Vec<(String, String)>) {
    move |_| {
        let (held, _) = x11_world(&spec);
        let env = vec![
            (DISPLAY.to_owned(), held.display().to_owned()),
            ("DISPLAY".to_owned(), held.display().to_owned()),
        ];
        (held, env)
    }
}

/// One Xvfb with a managed client, a scripted window manager and the log it
/// must end with, and the id of the client.
pub(in crate::system::focus) fn x11_world(spec: &Spec) -> (Held, u32) {
    {
        let seam = Seam::start();
        let names = names_of(&seam);
        let client = seam.window(std::process::id());
        set_title(&seam, client, TITLE);
        let other = seam.window(0);
        let mut windows = vec![client, other];
        if spec.blocker {
            let about = create_client(&seam.connection, seam.root, &names, "About", Some(client));
            windows.push(about);
        }
        if let Some(desktop) = spec.desktop {
            seam.connection
                .change_property32(
                    PropMode::REPLACE,
                    client,
                    seam.atom("_NET_WM_DESKTOP"),
                    AtomEnum::CARDINAL,
                    &[desktop],
                )
                .expect("desktop");
        }
        if spec.hidden {
            seam.connection
                .change_property32(
                    PropMode::REPLACE,
                    client,
                    names.state,
                    AtomEnum::ATOM,
                    &[seam.atom("_NET_WM_STATE_HIDDEN")],
                )
                .expect("hidden");
        }
        publish(&seam.connection, seam.root, &windows, &names);
        if spec.stacking_unreadable {
            seam.connection
                .change_property32(
                    PropMode::REPLACE,
                    client,
                    names.state,
                    AtomEnum::ATOM,
                    &[seam.atom("_SEAM_STATE_PADDING"); 65],
                )
                .expect("a state longer than a stacking read takes");
        }
        let active = if spec.initial == Initial::Client {
            client
        } else {
            other
        };
        for (atom, kind, value) in [
            (names.active, AtomEnum::WINDOW, active),
            (names.current, AtomEnum::CARDINAL, 0),
        ] {
            seam.connection
                .change_property32(PropMode::REPLACE, seam.root, atom, kind, &[value])
                .expect("root");
        }
        seam.declare_manager();
        seam.connection.flush().expect("flushed");
        let manager = start_manager(
            seam.server.display.clone(),
            names,
            client,
            windows,
            spec.steps.clone(),
        );
        (
            Held {
                _seam: seam,
                manager,
                expected: spec.log.clone(),
            },
            client,
        )
    }
}

pub(in crate::system::focus) fn caps_of(scene: &Scene) -> Arc<SessionCapabilities> {
    Arc::new(SessionCapabilities::for_test(
        DesktopTransport::X11Native(scene.variable(DISPLAY)),
        None,
    ))
}

pub(in crate::system::focus) fn deadline() -> Deadline {
    Deadline::after(15_000).expect("a deadline")
}

/// Runs `check` in the seam's child process against the listed frame of the
/// scripted application, with the Xvfb and the scripted manager of `spec`.
pub(in crate::system::focus) fn with_frame(
    test: &str,
    spec: Spec,
    check: impl FnOnce(&Scene, &Arc<SessionCapabilities>, &WindowInfo),
) {
    let frames = app(&spec);
    let mut apps = vec![frames];
    apps.extend(spec.extra_apps.clone());
    drive(test, &apps, world(spec), |scene| {
        let caps = caps_of(scene);
        let window = read_surface(&scene.bus, &caps, &scene.frame(0, 0), None, deadline())
            .expect("a read")
            .expect("the frame is listed")
            .0
            .info;
        check(scene, &caps, &window);
    });
}

pub(in crate::system::focus) fn run_case(
    test: &str,
    spec: Spec,
    check: impl FnOnce(Result<Activation, AdapterError>),
) {
    with_frame(&format!("{PREFIX}{test}"), spec, |scene, caps, window| {
        let txn =
            FocusTxn::new(&scene.bus, window, Arc::clone(caps), deadline()).expect("a transaction");
        check(run(&txn, window, deadline()));
    });
}

pub(in crate::system::focus) fn cause_of(error: &AdapterError) -> Option<&str> {
    error.details.as_ref()?["cause"].as_str()
}
