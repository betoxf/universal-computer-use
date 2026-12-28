use std::cell::Cell;

use agent_desktop_core::{
    AdapterError, AppInfo, DeliverySemantics, ErrorCode, InteractionPolicy, OperationReport,
    ProcessId,
};

use super::force::{Progress, Step, next_step};
use super::refusal::Standing;
use super::{Admission, Request, admit, refusal};
use crate::system::menu::menu_surface::NestedDialogs;
use crate::system::process::liveness::{Liveness, liveness_of};
use crate::system::process::ownership::Ownership;
use crate::system::process::process_facts::ProcessFacts;
use crate::system::process::process_instance::ProcessInstance;
use crate::system::process::process_lookup::Lookup;
use crate::system::signal::Signal;
use crate::system::x11::control::ControlError;
use crate::system::x11::protocol::Toplevel;
use crate::system::x11::protocol::WindowKind;

const TOKEN: &str = "10e75f567acd43a7bd9022951064ee2f:100";

fn app() -> AppInfo {
    AppInfo {
        aliases: Vec::new(),
        name: "Calculator".to_owned(),
        pid: ProcessId::new(42),
        bundle_id: None,
        process_instance: Some(TOKEN.to_owned()),
        presentation: None,
    }
}

fn request(force: bool) -> Request<'static> {
    Request {
        name: "Calculator",
        pid: 42,
        instance: Some(TOKEN),
        force,
        policy: InteractionPolicy::headless(),
    }
}

fn found() -> Lookup {
    Lookup::Found(ProcessFacts {
        executable: None,
        comm: "calculator".to_owned(),
        exe_basename: None,
        instance: TOKEN.to_owned(),
    })
}

fn proven() -> Result<Ownership, AdapterError> {
    Ok(Ownership::Proven)
}

fn untouched(error: &AdapterError, code: ErrorCode) {
    assert_eq!(error.code, code);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
}

#[test]
fn a_proven_known_live_process_is_admitted() {
    for force in [false, true] {
        let admitted = admit(&request(force), || Liveness::Alive, proven, found);
        assert_eq!(admitted.expect("admitted"), Admission::Proceed);
    }
}

#[test]
fn session_ownership_refuses_close_before_any_send_regardless_of_names() {
    for force in [false, true] {
        let error = admit(
            &request(force),
            || Liveness::Alive,
            || Ok(Ownership::Protected),
            found,
        )
        .expect_err("refused");
        untouched(&error, ErrorCode::InvalidArgs);
    }
}

#[test]
fn a_nameless_windowless_unlaunched_registered_process_is_refused_before_any_signal() {
    for force in [false, true] {
        let error = admit(
            &request(force),
            || Liveness::Alive,
            || Ok(Ownership::Unproven),
            found,
        )
        .expect_err("refused");
        untouched(&error, ErrorCode::ActionNotSupported);
    }
}

#[test]
fn unreadable_ownership_refuses_close_without_delivery() {
    for force in [false, true] {
        let error = admit(
            &request(force),
            || Liveness::Alive,
            || Err(AdapterError::not_supported("session ownership")),
            found,
        )
        .expect_err("refused");
        untouched(&error, ErrorCode::PlatformNotSupported);
    }
}

#[test]
fn a_process_whose_facts_cannot_be_read_is_not_closed() {
    let error = admit(
        &request(true),
        || Liveness::Alive,
        proven,
        || Lookup::Unreadable,
    )
    .expect_err("refused");
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
}

#[test]
fn a_missing_token_is_invalid_args_and_reads_nothing() {
    let reads = Cell::new(0);
    for force in [false, true] {
        let tokenless = Request {
            instance: None,
            ..request(force)
        };
        let error = admit(
            &tokenless,
            || {
                reads.set(reads.get() + 1);
                Liveness::Alive
            },
            proven,
            found,
        )
        .expect_err("refused");
        untouched(&error, ErrorCode::InvalidArgs);
    }
    assert_eq!(reads.get(), 0);
}

#[test]
fn an_instance_of_unknown_certainty_is_refused_before_any_read_of_the_process() {
    let unknown = ProcessInstance::from_boot("", 100).render();
    let reads = Cell::new(0);
    for force in [false, true] {
        let request = Request {
            instance: Some(&unknown),
            ..request(force)
        };
        let error = admit(
            &request,
            || {
                reads.set(reads.get() + 1);
                Liveness::Alive
            },
            || {
                reads.set(reads.get() + 1);
                proven()
            },
            found,
        )
        .expect_err("refused");
        untouched(&error, ErrorCode::ActionNotSupported);
    }
    assert_eq!(reads.get(), 0);
}

#[test]
fn a_changed_token_is_a_benign_admission_that_reads_no_ownership() {
    for force in [false, true] {
        let admitted = admit(
            &request(force),
            || Liveness::Gone,
            || panic!("ownership of a gone process is never read"),
            found,
        );
        assert_eq!(admitted.expect("benign"), Admission::AlreadyGone);
    }
}

#[test]
fn an_unreadable_proc_entry_is_no_proof_that_the_process_exited() {
    let unreadable = liveness_of(Err(()), TOKEN);
    for force in [false, true] {
        let error = admit(
            &request(force),
            || unreadable,
            proven,
            || Lookup::Unreadable,
        )
        .expect_err("refused, not already gone");
        untouched(&error, ErrorCode::ActionFailed);
    }
    assert_eq!(
        next_step(&Progress::default(), unreadable, std::time::Duration::ZERO),
        Step::Send(Signal::Term)
    );
}

#[test]
fn a_close_that_found_the_process_gone_is_reported_as_already_gone() {
    let report = OperationReport::from_close_dispatch(&app(), Ok(false)).expect("benign race");
    assert_eq!(report.disposition(), DeliverySemantics::not_delivered());
    assert!(report.result.steps.is_empty());
}

#[test]
fn a_close_that_exited_the_process_is_reported_as_verified() {
    let report = OperationReport::from_close_dispatch(&app(), Ok(true)).expect("closed");
    assert_eq!(
        report.disposition(),
        DeliverySemantics::delivered_verified()
    );
}

fn prompt() -> Standing {
    Standing {
        windows: vec![Toplevel {
            id: 1,
            title: "Save".to_owned(),
            kind: WindowKind::Dialog,
            transient: true,
        }],
        nested: Some(NestedDialogs {
            titles: Vec::new(),
            complete: true,
        }),
    }
}

#[test]
fn an_error_after_a_close_request_keeps_target_and_unverified_step_evidence() {
    let blocked = refusal::dialog_pending(&request(false), &prompt(), true);
    let error = OperationReport::from_close_dispatch(&app(), Err(blocked)).expect_err("blocks");
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    let details = error.details.expect("dispatch evidence");
    assert_eq!(details["target"]["kind"], "app");
    assert_eq!(details["steps"][0]["label"], "terminate_request");
    assert_eq!(details["steps"][0]["verified"], false);
}

#[test]
fn failed_close_sends_name_the_target_without_claiming_a_completed_step() {
    let failed = refusal::send_failed(&request(false), ControlError::SendFailed)
        .with_disposition(DeliverySemantics::uncertain());
    let error = OperationReport::from_close_dispatch(&app(), Err(failed)).expect_err("failed");
    assert_eq!(error.disposition, DeliverySemantics::uncertain());
    let details = error.details.expect("target evidence");
    assert_eq!(details["target"]["kind"], "app");
    assert!(details.get("steps").is_none());
}
