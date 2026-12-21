use std::process::Command;

use agent_desktop_core::{DeliverySemantics, ErrorCode, ProcessIdentity};

use super::super::*;
use super::seam_tests::{cause_of, display, gate};
use crate::system::focus::focus_window::seam_world::{Initial, Spec, with_frame};
use crate::system::process::process_facts;
use crate::tree::vocabulary::states::{SHOWING, VISIBLE};

const PREFIX: &str = "system::focus::key_dispatch::seam_tests::preconditions_tests::";

#[test]
fn the_owner_of_the_active_window_with_an_active_frame_passes_the_gate() {
    with_frame(
        &format!("{PREFIX}the_owner_of_the_active_window_with_an_active_frame_passes_the_gate"),
        Spec::new(Initial::Client, &[], &[]),
        |scene, _, window| {
            gate(scene, &display(), window, false).expect("the owner of the active window");
            gate(scene, &display(), window, true).expect("the exact window");
        },
    );
}

#[test]
fn a_window_the_manager_does_not_name_fails_the_display_measure() {
    with_frame(
        &format!("{PREFIX}a_window_the_manager_does_not_name_fails_the_display_measure"),
        Spec::new(Initial::Other, &[], &[]),
        |scene, _, window| {
            let error =
                gate(scene, &display(), window, false).expect_err("another window is active");
            assert_eq!(cause_of(&error), Some("display_active_window"));
            assert_eq!(error.disposition, DeliverySemantics::not_delivered());
            let exact =
                gate(scene, &display(), window, true).expect_err("another window is active");
            assert_eq!(cause_of(&exact), Some("exact_window_focus_unconfirmed"));
        },
    );
}

#[test]
fn a_frame_that_does_not_report_active_fails_the_frame_measure() {
    let mut spec = Spec::new(Initial::Client, &[], &[]);
    spec.states = vec![SHOWING, VISIBLE];
    with_frame(
        &format!("{PREFIX}a_frame_that_does_not_report_active_fails_the_frame_measure"),
        spec,
        |scene, _, window| {
            let error = gate(scene, &display(), window, false).expect_err("the frame is inactive");
            assert_eq!(cause_of(&error), Some("frame_not_active"));
            let exact = gate(scene, &display(), window, true).expect_err("the frame is inactive");
            assert_eq!(cause_of(&exact), Some("exact_window_focus_unconfirmed"));
        },
    );
}

#[test]
fn a_real_stopped_or_exited_target_is_refused_before_any_key() {
    let mut child = Command::new("sleep")
        .arg("30")
        .spawn()
        .expect("sleep starts");
    let instance = process_facts::read(child.id()).expect("readable").instance;
    let process = ProcessIdentity::new(child.id(), instance);
    Command::new("kill")
        .args(["-STOP", &child.id().to_string()])
        .status()
        .expect("stopped");
    for _ in 0..400 {
        if crate::system::process::proc_stat::is_stopped(child.id()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let stopped = require_process(&process).expect_err("stopped");
    assert_eq!(stopped.code, ErrorCode::AppUnresponsive);
    assert_eq!(stopped.disposition, DeliverySemantics::not_delivered());
    let _ = Command::new("kill")
        .args(["-CONT", &child.id().to_string()])
        .status();
    let _ = child.kill();
    let _ = child.wait();
    let gone = require_process(&process).expect_err("exited");
    assert_eq!(gone.code, ErrorCode::AppUnresponsive);
    assert_eq!(
        gone.details.as_ref().expect("details")["physical_delivery_started"],
        false
    );
}
