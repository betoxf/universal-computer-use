use std::cell::RefCell;
use std::collections::VecDeque;
use std::process::Command;
use std::sync::Arc;

use agent_desktop_core::{DeliverySemantics, ProcessId, ProcessIdentity, WindowInfo};

use super::txn::PopupTxn;
use super::{close_popup_with, verify_live_process, verify_window_identity};
use crate::system::SharedBus;
use crate::system::bus::window_id;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::process::process_facts::{self, ProcessFacts};
use crate::system::process::process_lookup::Lookup;
use crate::tree::test_support::atspi_seam::{Scene, drive};
use crate::tree::test_support::helpers::deadline;
use crate::tree::test_support::scripted_tree::{ScriptedApp, ScriptedNode};
use crate::tree::vocabulary::role_numbers::{COMBO_BOX, MENU};
use crate::tree::vocabulary::states::{SHOWING, VISIBLE};

const PID: u32 = 4242;
const INSTANCE: &str = "0123456789abcdef0123456789abcdef:100";
const PREFIX: &str = "system::focus::escape_popup::stage_tests::";

fn facts(instance: &str) -> ProcessFacts {
    ProcessFacts {
        executable: None,
        comm: "app".to_owned(),
        exe_basename: None,
        instance: instance.to_owned(),
    }
}

fn process() -> ProcessIdentity {
    ProcessIdentity::new(ProcessId::new(PID), INSTANCE)
}

fn window(instance: Option<&str>) -> WindowInfo {
    WindowInfo {
        id: window_id::encode(":1.42", "/org/a11y/atspi/accessible/root").expect("window id"),
        title: "target".into(),
        app: "app".into(),
        pid: ProcessId::new(PID),
        process_instance: instance.map(str::to_owned),
        bounds: None,
        state: Default::default(),
    }
}

fn app(with_menu: bool, actions: &[&str]) -> ScriptedApp {
    let mut frame = ScriptedNode::frame("Popup frame", &[SHOWING, VISIBLE]);
    if with_menu {
        let mut owner = ScriptedNode::frame("Owner", &[SHOWING, VISIBLE]);
        owner.role = COMBO_BOX;
        owner.actions = actions.iter().map(|name| (*name).to_owned()).collect();
        let mut menu = ScriptedNode::frame("Menu", &[SHOWING, VISIBLE]);
        menu.role = MENU;
        owner.children = vec![menu];
        frame.children = vec![owner];
    }
    ScriptedApp {
        name: "popup-app".to_owned(),
        frames: vec![frame],
    }
}

fn caps() -> Arc<SessionCapabilities> {
    Arc::new(SessionCapabilities::for_test(
        DesktopTransport::Wayland("/nonexistent/wayland-0".into()),
        None,
    ))
}

fn instance_of(pid: u32) -> String {
    process_facts::read(pid).expect("readable").instance
}

fn own(scene: &Scene) -> (ProcessIdentity, WindowInfo) {
    let identity = ProcessIdentity::new(scene.pid, instance_of(scene.pid));
    let frame = scene.frame(0, 0);
    let mut info = window(Some(&identity.instance));
    info.id = window_id::encode(frame.bus_name(), frame.path()).expect("a window id");
    info.pid = identity.pid;
    (identity, info)
}

fn nothing(_: &crate::tree::test_support::atspi_seam::AtspiSeam) -> ((), Vec<(String, String)>) {
    ((), Vec::new())
}

fn live_now(pid: u32) -> Lookup {
    process_facts::lookup(pid)
}

#[test]
fn a_live_process_must_keep_its_instance() {
    let expected = process();
    assert!(verify_live_process(&expected, &Lookup::Found(facts(INSTANCE))).is_ok());
    for live in [
        Lookup::Gone,
        Lookup::Unreadable,
        Lookup::Found(facts("boot:other")),
    ] {
        let error = verify_live_process(&expected, &live).expect_err("refused");
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    }
}

#[test]
fn a_window_must_carry_the_original_instance() {
    let expected = process();
    assert!(verify_window_identity(&expected, &window(Some(INSTANCE))).is_ok());
    for instance in [None, Some("recycled")] {
        let error = verify_window_identity(&expected, &window(instance)).expect_err("refused");
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    }
}

fn scripted(
    name: &str,
    app: ScriptedApp,
    check: impl FnOnce(&Scene, &PopupTxn, &ProcessIdentity, &WindowInfo),
) {
    drive(&format!("{PREFIX}{name}"), &[app], nothing, |scene| {
        let caps = caps();
        let txn = PopupTxn {
            bus: &scene.bus,
            caps: &caps,
        };
        let (identity, info) = own(scene);
        check(scene, &txn, &identity, &info);
    });
}

#[test]
fn matching_identity_and_bus_ownership_reach_the_action_and_the_popup_closes() {
    scripted(
        "matching_identity_and_bus_ownership_reach_the_action_and_the_popup_closes",
        app(true, &["collapse"]),
        |_, txn, identity, info| {
            let settled = close_popup_with(txn, &live_now, identity, Some(info), deadline(10_000))
                .expect("closed")
                .expect("a popup answered");
            assert_eq!(settled.action, "press");
            assert_eq!(
                settled.disposition(),
                DeliverySemantics::delivered_verified()
            );
            let again = close_popup_with(txn, &live_now, identity, Some(info), deadline(10_000))
                .expect("a second look");
            assert!(again.is_none(), "the dismissed popup is closed");
        },
    );
}

#[test]
fn an_open_popup_with_no_dismissal_verb_leaves_core_s_refusal() {
    scripted(
        "an_open_popup_with_no_dismissal_verb_leaves_core_s_refusal",
        app(true, &["activate"]),
        |_, txn, identity, info| {
            let outcome = close_popup_with(txn, &live_now, identity, Some(info), deadline(10_000));
            assert!(outcome.expect("no error").is_none());
        },
    );
}

#[test]
fn a_window_with_no_open_popup_leaves_core_s_refusal() {
    scripted(
        "a_window_with_no_open_popup_leaves_core_s_refusal",
        app(false, &[]),
        |_, txn, identity, info| {
            let outcome = close_popup_with(txn, &live_now, identity, Some(info), deadline(10_000));
            assert!(outcome.expect("no error").is_none());
        },
    );
}

#[test]
fn a_process_that_changed_before_or_after_discovery_fails_closed() {
    scripted(
        "a_process_that_changed_before_or_after_discovery_fails_closed",
        app(true, &["collapse"]),
        |scene, txn, identity, info| {
            let own_instance = identity.instance.clone();
            for sequence in [
                vec![Lookup::Gone],
                vec![Lookup::Unreadable],
                vec![Lookup::Found(facts("boot:other"))],
            ] {
                let queue = RefCell::new(VecDeque::from(sequence));
                let live = |_: u32| queue.borrow_mut().pop_front().unwrap_or(Lookup::Gone);
                let error = close_popup_with(txn, &live, identity, Some(info), deadline(10_000))
                    .expect_err("refused");
                assert_eq!(error.disposition, DeliverySemantics::not_delivered());
            }
            let queue = RefCell::new(VecDeque::from([
                Lookup::Found(facts(&own_instance)),
                Lookup::Found(facts("boot:other")),
            ]));
            let live = |_: u32| queue.borrow_mut().pop_front().unwrap_or(Lookup::Gone);
            let error =
                close_popup_with(txn, &live, identity, None, deadline(10_000)).expect_err("after");
            assert_eq!(error.disposition, DeliverySemantics::not_delivered());
            let _ = scene;
        },
    );
}

#[test]
fn a_window_of_another_generation_fails_closed_before_any_read() {
    let caps = caps();
    let bus = SharedBus::default();
    let txn = PopupTxn {
        bus: &bus,
        caps: &caps,
    };
    for instance in [None, Some("recycled")] {
        let target = window(instance);
        let live = |_: u32| Lookup::Found(facts(INSTANCE));
        let error = close_popup_with(&txn, &live, &process(), Some(&target), deadline(10_000))
            .expect_err("refused");
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    }
}

#[test]
fn a_window_that_cannot_be_read_is_not_a_delivery() {
    let caps = caps();
    let bus = SharedBus::default();
    let txn = PopupTxn {
        bus: &bus,
        caps: &caps,
    };
    let live = |_: u32| Lookup::Found(facts(INSTANCE));
    let target = window(Some(INSTANCE));
    let error = close_popup_with(&txn, &live, &process(), Some(&target), deadline(10_000))
        .expect_err("refused");
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
}

#[test]
fn a_foreign_bus_owner_before_the_action_fails_closed() {
    scripted(
        "a_foreign_bus_owner_before_the_action_fails_closed",
        app(true, &["collapse"]),
        |scene, txn, _, info| {
            let mut child = Command::new("sleep")
                .arg("30")
                .spawn()
                .expect("sleep starts");
            let foreign = ProcessIdentity::new(child.id(), instance_of(child.id()));
            let mut target = info.clone();
            target.pid = foreign.pid;
            target.process_instance = Some(foreign.instance.clone());
            let outcome =
                close_popup_with(txn, &live_now, &foreign, Some(&target), deadline(10_000));
            let _ = child.kill();
            let _ = child.wait();
            let error = outcome.expect_err("another process owns the bus name");
            assert_eq!(error.disposition, DeliverySemantics::not_delivered());
            let _ = scene;
        },
    );
}
