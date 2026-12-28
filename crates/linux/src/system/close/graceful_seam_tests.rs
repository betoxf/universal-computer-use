use std::process::{Child, Command};
use std::time::{Duration, Instant};

use agent_desktop_core::{DeliverySemantics, InteractionPolicy};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, PropMode};
use x11rb::wrapper::ConnectionExt as WrapperExt;

use super::super::force::Target;
use super::super::{Live, Request};
use super::{Waited, fan_out, read_standing, request_close, settled, wait_gone};
use crate::system::SharedBus;
use crate::system::display::display_error::DisplayCause;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::process::liveness::Liveness;
use crate::system::process::process_facts;
use crate::system::x11::seam::Seam;
use crate::tree::test_support::helpers::deadline;

struct Child30(Child);

impl Child30 {
    fn start() -> Self {
        Self(
            Command::new("sleep")
                .arg("30")
                .spawn()
                .expect("sleep starts"),
        )
    }

    fn pid(&self) -> u32 {
        self.0.id()
    }

    fn instance(&self) -> String {
        process_facts::read(self.pid())
            .expect("the child is readable")
            .instance
    }

    fn exit(&mut self) {
        self.0.kill().expect("killed");
        self.0.wait().expect("reaped");
    }
}

impl Drop for Child30 {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn request<'a>(child: &Child30, instance: &'a str) -> Request<'a> {
    Request {
        name: "Fixture",
        pid: child.pid(),
        instance: Some(instance),
        force: false,
        policy: InteractionPolicy::headless(),
    }
}

fn live<'a>(
    bus: &'a SharedBus,
    caps: &'a SessionCapabilities,
    child: &Child30,
    instance: &'a str,
) -> Live<'a> {
    Live {
        bus,
        caps,
        target: Target {
            pid: child.pid(),
            instance,
            deadline: deadline(4_000),
            started: Instant::now(),
        },
    }
}

fn publish(seam: &Seam, windows: &[u32]) {
    seam.connection
        .change_property32(
            PropMode::REPLACE,
            seam.root,
            seam.atom("_NET_CLIENT_LIST_STACKING"),
            AtomEnum::WINDOW,
            windows,
        )
        .expect("stacking list");
    seam.connection.flush().expect("flushed");
}

fn dialog_of(seam: &Seam, pid: u32, title: &str) -> u32 {
    let window = seam.window(pid);
    seam.connection
        .change_property32(
            PropMode::REPLACE,
            window,
            seam.atom("_NET_WM_WINDOW_TYPE"),
            AtomEnum::ATOM,
            &[seam.atom("_NET_WM_WINDOW_TYPE_DIALOG")],
        )
        .expect("type");
    seam.connection
        .change_property8(
            PropMode::REPLACE,
            window,
            seam.atom("_NET_WM_NAME"),
            seam.atom("UTF8_STRING"),
            title.as_bytes(),
        )
        .expect("title");
    seam.connection.flush().expect("flushed");
    window
}

fn managed_seam() -> Seam {
    let mut seam = Seam::start();
    seam.become_manager();
    seam
}

fn no_display() -> SessionCapabilities {
    SessionCapabilities::for_test(DesktopTransport::BusOnly(DisplayCause::NotConfigured), None)
}

#[test]
fn a_child_that_exited_before_the_route_read_closes_as_already_gone() {
    let mut child = Child30::start();
    let instance = child.instance();
    child.exit();
    let bus = SharedBus::default();
    let caps = no_display();
    let live = live(&bus, &caps, &child, &instance);

    let closed = request_close(&live, &request(&child, &instance));

    assert!(!closed.expect("gone is not a failure"));
}

#[test]
fn a_live_child_on_an_unavailable_route_is_refused() {
    let child = Child30::start();
    let instance = child.instance();
    let bus = SharedBus::default();
    let caps = no_display();
    let live = live(&bus, &caps, &child, &instance);

    let refused = request_close(&live, &request(&child, &instance)).expect_err("no route");

    assert_eq!(refused.disposition, DeliverySemantics::not_delivered());
}

#[test]
fn a_standing_dialog_is_refused_before_any_close_request_goes_out() {
    let child = Child30::start();
    let instance = child.instance();
    let seam = managed_seam();
    let main = seam.window(child.pid());
    let dialog = dialog_of(&seam, child.pid(), "Save changes?");
    publish(&seam, &[main, dialog]);
    let (bus, caps) = (SharedBus::default(), seam.caps());
    let live = live(&bus, &caps, &child, &instance);

    let refused = request_close(&live, &request(&child, &instance)).expect_err("a dialog stands");

    assert_eq!(refused.disposition, DeliverySemantics::not_delivered());
    assert_eq!(
        refused.details.as_ref().expect("details")["cause"],
        "dialog_pending"
    );
    assert!(seam.next_message(Duration::from_millis(400)).is_none());
}

#[test]
fn a_close_request_reaches_every_window_of_the_process() {
    let child = Child30::start();
    let instance = child.instance();
    let seam = managed_seam();
    let windows = [seam.window(child.pid()), seam.window(child.pid())];
    publish(&seam, &windows);
    let (bus, caps) = (SharedBus::default(), seam.caps());
    let live = live(&bus, &caps, &child, &instance);

    let sent = fan_out(&live, &request(&child, &instance), &windows).expect("requests go out");

    assert!(sent);
    let mut reached: Vec<u32> = (0..2)
        .map(|_| {
            seam.next_message(Duration::from_secs(2))
                .expect("a close request arrives")
                .window
        })
        .collect();
    reached.sort_unstable();
    let mut wanted = windows.to_vec();
    wanted.sort_unstable();
    assert_eq!(reached, wanted);
}

#[test]
fn a_dialog_that_opens_after_the_request_ends_the_wait_with_its_title() {
    let child = Child30::start();
    let instance = child.instance();
    let seam = managed_seam();
    let main = seam.window(child.pid());
    publish(&seam, &[main]);
    let (bus, caps) = (SharedBus::default(), seam.caps());
    let live = live(&bus, &caps, &child, &instance);
    let before = read_standing(&live).expect("the windows read");
    assert!(!before.has_dialog());
    let dialog = dialog_of(&seam, child.pid(), "Save changes?");
    publish(&seam, &[main, dialog]);

    let waited = wait_gone(&live);

    let Waited::Dialog(standing) = waited else {
        panic!("the wait must end on the dialog: {waited:?}")
    };
    assert!(
        standing
            .windows
            .iter()
            .any(|window| window.id == dialog && window.title == "Save changes?")
    );
}

#[test]
fn a_child_that_exits_between_the_dialog_read_and_the_settle_closes_without_a_refusal() {
    let mut child = Child30::start();
    let instance = child.instance();
    let seam = managed_seam();
    let main = seam.window(child.pid());
    let dialog = dialog_of(&seam, child.pid(), "Save changes?");
    publish(&seam, &[main, dialog]);
    let (bus, caps) = (SharedBus::default(), seam.caps());
    let live = live(&bus, &caps, &child, &instance);
    let first = read_standing(&live).expect("the windows read");
    assert!(first.has_dialog());
    child.exit();

    assert!(settled(&live, first).is_none());
    assert_eq!(live.target.liveness(), Liveness::Gone);
}

#[test]
fn a_dialog_that_stays_is_reported_by_the_settle() {
    let child = Child30::start();
    let instance = child.instance();
    let seam = managed_seam();
    let main = seam.window(child.pid());
    let dialog = dialog_of(&seam, child.pid(), "Save changes?");
    publish(&seam, &[main, dialog]);
    let (bus, caps) = (SharedBus::default(), seam.caps());
    let live = live(&bus, &caps, &child, &instance);
    let first = read_standing(&live).expect("the windows read");

    let standing = settled(&live, first).expect("the child is still running");

    assert!(standing.has_dialog());
}
