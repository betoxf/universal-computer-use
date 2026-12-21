use std::io::Read;
use std::process::{Command, Stdio};

use agent_desktop_core::{Deadline, DeliverySemantics, ErrorCode};

use crate::tree::element::ancestry;
use crate::tree::live_read::reader_scope::with_reader;
use crate::tree::properties::field::ReadPurpose;
use crate::tree::surfaces::modal_gate::ensure_unblocked;
use crate::tree::test_support::atspi_seam::{AtspiSeam, Scene, drive};
use crate::tree::test_support::scripted_tree::{ScriptedApp, ScriptedNode};
use crate::tree::vocabulary::role_numbers::PUSH_BUTTON;
use crate::tree::vocabulary::states::{MODAL, SHOWING, VISIBLE};
use crate::tree::{AtspiElement, atspi_element};

const PREFIX: &str = "tree::live_read::modal_tests::";

fn button(name: &str) -> ScriptedNode {
    let mut node = ScriptedNode::frame(name, &[SHOWING, VISIBLE]);
    node.role = PUSH_BUTTON;
    node
}

fn frame(name: &str, states: &[u32], children: Vec<ScriptedNode>) -> ScriptedNode {
    let mut node = ScriptedNode::frame(name, states);
    node.children = children;
    node
}

fn app(frames: Vec<ScriptedNode>) -> ScriptedApp {
    ScriptedApp {
        name: "modal-app".to_owned(),
        frames,
    }
}

fn parent_and_dialog(dialog_states: &[u32]) -> ScriptedApp {
    app(vec![
        frame("Calculator", &[SHOWING, VISIBLE], vec![button("7")]),
        frame("Preferences", dialog_states, vec![button("OK")]),
    ])
}

fn nothing(_: &AtspiSeam) -> ((), Vec<(String, String)>) {
    ((), Vec::new())
}

fn deadline() -> Deadline {
    Deadline::after(15_000).expect("a deadline")
}

fn target_of(scene: &Scene, frame_index: usize, path: &str) -> AtspiElement {
    let frame = scene.frame(0, frame_index);
    let mut target = AtspiElement::new(frame.bus_name(), path, scene.pid);
    target.set_ancestry(ancestry::of_root(&frame));
    target
}

fn gate(scene: &Scene, target: AtspiElement) -> Result<(), agent_desktop_core::AdapterError> {
    let handle = target.into_native_handle();
    with_reader(
        (&scene.bus, None),
        &handle,
        deadline(),
        ReadPurpose::Element,
        |reader, handle| ensure_unblocked(reader, atspi_element(handle)?, deadline()),
    )
}

fn cause_of(error: &agent_desktop_core::AdapterError) -> Option<&str> {
    error.details.as_ref()?["cause"].as_str()
}

fn run(test: &str, app: ScriptedApp, check: impl FnOnce(&Scene)) {
    drive(&format!("{PREFIX}{test}"), &[app], nothing, check);
}

#[test]
fn a_showing_modal_dialog_blocks_the_enabled_parent_but_admits_its_own_control() {
    run(
        "a_showing_modal_dialog_blocks_the_enabled_parent_but_admits_its_own_control",
        parent_and_dialog(&[MODAL, SHOWING]),
        |scene| {
            let error = gate(scene, target_of(scene, 0, "/scripted/3")).unwrap_err();
            assert_eq!(error.code, ErrorCode::ActionFailed);
            assert!(!error.permits_retry_by_default());
            assert_eq!(error.disposition, DeliverySemantics::not_delivered());
            let details = error.details.as_ref().expect("details");
            assert_eq!(details["cause"], "blocked_by_modal_dialog");
            assert_eq!(details["dialog"], "Preferences");
            assert_eq!(details["physical_delivery_started"], false);
            assert_eq!(details["semantic_delivery_started"], false);
            assert!(
                error
                    .suggestion
                    .as_ref()
                    .unwrap()
                    .contains("Act in the dialog")
            );
            gate(scene, target_of(scene, 1, "/scripted/4")).expect("the dialog's own control");
        },
    );
}

fn unblocked_by(test: &str, states: &[u32]) {
    run(test, parent_and_dialog(states), |scene| {
        gate(scene, target_of(scene, 0, "/scripted/3")).expect("not blocked");
    });
}

#[test]
fn a_dialog_that_is_modal_but_not_showing_does_not_block_the_parent() {
    unblocked_by(
        "a_dialog_that_is_modal_but_not_showing_does_not_block_the_parent",
        &[MODAL],
    );
}

#[test]
fn a_dialog_that_is_showing_but_not_modal_does_not_block_the_parent() {
    unblocked_by(
        "a_dialog_that_is_showing_but_not_modal_does_not_block_the_parent",
        &[SHOWING],
    );
}

#[test]
fn a_dialog_with_no_state_bit_set_does_not_block_the_parent() {
    unblocked_by(
        "a_dialog_with_no_state_bit_set_does_not_block_the_parent",
        &[VISIBLE],
    );
}

#[test]
fn a_renderer_target_checks_its_owning_frames_dialogs() {
    run(
        "a_renderer_target_checks_its_owning_frames_dialogs",
        parent_and_dialog(&[MODAL, SHOWING]),
        |scene| {
            let frame = scene.frame(0, 0);
            let mut renderer = AtspiElement::new(":1.99", "/button", 99);
            renderer.set_ancestry(ancestry::of_root(&frame));
            let error = gate(scene, renderer).unwrap_err();
            assert_eq!(cause_of(&error), Some("blocked_by_modal_dialog"));
            assert_eq!(error.disposition, DeliverySemantics::not_delivered());
        },
    );
}

#[test]
fn a_menu_owner_spoofing_the_shell_comm_is_still_blocked_by_its_modal() {
    run(
        "a_menu_owner_spoofing_the_shell_comm_is_still_blocked_by_its_modal",
        parent_and_dialog(&[MODAL, SHOWING]),
        |scene| {
            let mut owner = Command::new("sh")
                .args([
                    "-c",
                    "printf gnome-shell > /proc/self/comm; printf ready; read -r line",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut ready = [0; 5];
            owner.stdout.take().unwrap().read_exact(&mut ready).unwrap();
            let comm = std::fs::read_to_string(format!("/proc/{}/comm", owner.id())).unwrap();
            let frame = scene.frame(0, 0);
            let mut menu = AtspiElement::new(frame.bus_name(), "/scripted/3", owner.id());
            menu.set_ancestry(ancestry::of_root(&AtspiElement::new(
                frame.bus_name(),
                "/menu",
                owner.id(),
            )));
            menu.set_menu_owner(&frame);
            let blocked = gate(scene, menu);
            drop(owner.stdin.take());
            owner.wait().unwrap();
            assert_eq!(ready, *b"ready");
            assert_eq!(comm.trim(), "gnome-shell");
            let error = blocked.expect_err("a spoofed process name must not bypass the modal");
            assert_eq!(error.code, ErrorCode::ActionFailed);
            assert_eq!(cause_of(&error), Some("blocked_by_modal_dialog"));
            assert_eq!(error.disposition, DeliverySemantics::not_delivered());
        },
    );
}

#[test]
fn sibling_modal_dialogs_each_admit_their_own_control_and_block_the_window_behind_them() {
    let twin = app(vec![
        frame("Calculator", &[SHOWING, VISIBLE], vec![button("7")]),
        frame("First", &[MODAL, SHOWING], vec![button("OK")]),
        frame("Second", &[MODAL, SHOWING], vec![button("OK")]),
    ]);
    run(
        "sibling_modal_dialogs_each_admit_their_own_control_and_block_the_window_behind_them",
        twin,
        |scene| {
            gate(scene, target_of(scene, 1, "/scripted/5")).expect("the first dialog's control");
            gate(scene, target_of(scene, 2, "/scripted/6")).expect("the second dialog's control");
            let error = gate(scene, target_of(scene, 0, "/scripted/4")).unwrap_err();
            assert_eq!(cause_of(&error), Some("blocked_by_modal_dialog"));
        },
    );
}

#[test]
fn a_nested_modal_blocks_its_enabled_sibling_and_admits_what_it_holds() {
    let nested = app(vec![frame(
        "Calculator",
        &[SHOWING, VISIBLE],
        vec![
            button("7"),
            frame("Sheet", &[MODAL, SHOWING], vec![button("Inside")]),
        ],
    )]);
    run(
        "a_nested_modal_blocks_its_enabled_sibling_and_admits_what_it_holds",
        nested,
        |scene| {
            let error = gate(scene, target_of(scene, 0, "/scripted/2")).unwrap_err();
            assert_eq!(cause_of(&error), Some("blocked_by_modal_dialog"));
            assert_eq!(error.disposition, DeliverySemantics::not_delivered());
            let frame = scene.frame(0, 0);
            let mut inside = AtspiElement::new(frame.bus_name(), "/scripted/4", scene.pid);
            inside.set_ancestry(ancestry::of_root(&AtspiElement::new(
                frame.bus_name(),
                "/scripted/3",
                scene.pid,
            )));
            gate(scene, inside).expect("the nested sheet's own control");
        },
    );
}
