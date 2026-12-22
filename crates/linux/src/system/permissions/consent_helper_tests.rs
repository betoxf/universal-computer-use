use super::*;
use crate::input::wayland::eis::StartAnswer;
use crate::input::wayland::eis_peer::{Script, ScriptedWire};
use crate::system::display::session_services::{Facts, ServiceFact};
use crate::system::permissions::consent_record::{pending_alive, read_result};
use crate::system::permissions::grant_token::read_in;
use crate::system::test_support::scratch_dir::ScratchDir;

fn run(name: &str, answer: StartAnswer) -> (Outcome, ScratchDir) {
    let (outcome, dir, _) = run_seen(name, answer);
    (outcome, dir)
}

fn run_seen(name: &str, answer: StartAnswer) -> (Outcome, ScratchDir, bool) {
    let dir = ScratchDir::new(&format!("ad-consent-run-{name}"));
    let script = Script::in_dir(&dir);
    script.answering(answer);
    let live = Deadline::after(10_000).expect("a deadline");
    let outcome = consent(ScriptedWire::of(&script), &dir, live, live);
    (outcome, dir, script.pending_seen_at_start())
}

fn granted(token: Option<&str>) -> StartAnswer {
    StartAnswer::Granted {
        devices: 3,
        restore_token: token.map(str::to_owned),
    }
}

#[test]
fn the_request_waits_for_the_dialog_behind_a_pending_record() {
    let (_, _, seen) = run_seen("waiting", granted(Some("tok_8")));
    assert!(seen);
}

#[test]
fn an_answered_dialog_stores_the_token_and_leaves_no_pending_record() {
    let (outcome, dir) = run("granted", granted(Some("tok_9")));
    assert_eq!(outcome, Outcome::Granted);
    assert_eq!(read_in(&dir).as_deref(), Some("tok_9"));
    assert!(!pending_alive(&dir, now_ms()));
    assert_eq!(read_result(&dir), None);
}

#[test]
fn a_grant_without_a_token_is_recorded_as_not_persisted() {
    let (outcome, dir) = run("untoken", granted(None));
    assert_eq!(outcome, Outcome::Ended(ConsentResult::NotPersisted));
    assert_eq!(read_result(&dir), Some(ConsentResult::NotPersisted));
    assert!(!pending_alive(&dir, now_ms()));
}

#[test]
fn a_refusal_and_an_unanswered_dialog_are_recorded() {
    let (refused, dir) = run("refused", StartAnswer::Refused { code: 1 });
    assert_eq!(refused, Outcome::Ended(ConsentResult::Refused));
    assert_eq!(read_result(&dir), Some(ConsentResult::Refused));
    let (silent, dir) = run("silent", StartAnswer::Unanswered);
    assert_eq!(silent, Outcome::Ended(ConsentResult::Unanswered));
    assert_eq!(read_result(&dir), Some(ConsentResult::Unanswered));
}

fn no_grant() -> Facts {
    Facts {
        remote_desktop: ServiceFact::Absent,
        virtual_keyboard: ServiceFact::Absent,
        virtual_pointer: ServiceFact::Absent,
        portal_grant: ServiceFact::Absent,
        ..Facts::UNREAD
    }
}

fn scratch(name: &str) -> ScratchDir {
    ScratchDir::new(&format!("ad-consent-req-{name}"))
}

#[test]
fn a_request_starts_one_helper_and_answers_pending_like_the_macos_prompt() {
    let dir = scratch("first");
    let mut started = 0;
    let error = request_with(&no_grant(), Some(&dir), |dir| {
        started += 1;
        write_pending(dir, std::process::id(), now_ms() + 120_000)
            .map_err(|e| refusal(&e.to_string()))
    })
    .unwrap_err();
    assert_eq!(started, 1);
    assert_eq!(error.code, ErrorCode::PermDenied);
    assert_eq!(
        error.details.as_ref().unwrap()["kind"],
        "automation_permission_pending"
    );
    assert!(
        error
            .suggestion
            .unwrap()
            .contains("agent-desktop permissions")
    );
    let again = request_with(&no_grant(), Some(&dir), |_| {
        started += 1;
        Ok(())
    })
    .unwrap_err();
    assert_eq!(started, 1);
    assert_eq!(
        again.details.as_ref().unwrap()["kind"],
        "automation_permission_pending"
    );
}

#[test]
fn a_granted_or_carried_session_returns_without_a_helper() {
    let dir = scratch("done");
    let never = |_: &Path| -> Result<(), AdapterError> { panic!("no helper may start") };
    let granted = Facts {
        portal_grant: ServiceFact::Present,
        ..no_grant()
    };
    assert!(request_with(&granted, Some(&dir), never).is_ok());
    let carried = Facts {
        remote_desktop: ServiceFact::Present,
        ..no_grant()
    };
    assert!(request_with(&carried, Some(&dir), never).is_ok());
}
