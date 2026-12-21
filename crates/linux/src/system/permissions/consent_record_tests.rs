use super::*;
use crate::system::test_support::scratch_dir::ScratchDir;

fn scratch(name: &str) -> ScratchDir {
    ScratchDir::new(&format!("ad-consent-{name}"))
}

fn facts(
    remote: ServiceFact,
    keyboard: ServiceFact,
    pointer: ServiceFact,
    grant: ServiceFact,
) -> Facts {
    Facts {
        remote_desktop: remote,
        virtual_keyboard: keyboard,
        virtual_pointer: pointer,
        portal_grant: grant,
        ..Facts::UNREAD
    }
}

#[test]
fn a_pending_record_counts_only_for_a_live_process_inside_its_bound() {
    let dir = scratch("pending");
    let now = now_ms();
    assert!(!pending_alive(&dir, now));
    write_pending(&dir, std::process::id(), now + 60_000).unwrap();
    assert!(pending_alive(&dir, now));
    assert!(!pending_alive(&dir, now + 61_000));
    clear_pending(&dir, std::process::id());
    assert!(!pending_alive(&dir, now));
    let mut gone = std::process::Command::new("true").spawn().unwrap();
    let dead = gone.id();
    gone.wait().unwrap();
    write_pending(&dir, dead, now + 60_000).unwrap();
    assert!(!pending_alive(&dir, now));
}

#[test]
fn a_clear_from_another_process_leaves_the_record() {
    let dir = scratch("pid-clear");
    let now = now_ms();
    let pid = std::process::id();
    write_pending(&dir, pid, now + 60_000).unwrap();
    clear_pending(&dir, pid.wrapping_add(1));
    assert!(pending_alive(&dir, now));
    clear_pending(&dir, pid);
    assert!(!pending_alive(&dir, now));
}

#[test]
fn a_scoped_pending_consent_lives_until_it_is_dropped() {
    let dir = scratch("scoped");
    let guard = PendingConsent::start_in(
        dir.path().to_path_buf(),
        Deadline::after(60_000).expect("a deadline"),
    )
    .expect("a pending record");
    assert!(pending_alive(&dir, now_ms()));
    drop(guard);
    assert!(!pending_alive(&dir, now_ms()));
}

#[test]
fn a_second_pending_consent_restores_the_first_when_it_ends() {
    let dir = scratch("scoped-nested");
    let path = dir.join(super::PENDING);
    let deadline = || Deadline::after(60_000).expect("a deadline");
    let outer = PendingConsent::start_in(dir.path().to_path_buf(), deadline())
        .expect("the first pending record");
    let first = std::fs::read_to_string(&path).expect("the first record");
    let inner = PendingConsent::start_in(dir.path().to_path_buf(), deadline())
        .expect("the second pending record");
    drop(inner);
    assert_eq!(
        std::fs::read_to_string(&path).expect("the restored record"),
        first
    );
    assert!(pending_alive(&dir, now_ms()));
    drop(outer);
    assert!(!pending_alive(&dir, now_ms()));
}

#[test]
fn the_state_follows_the_grant_the_pending_request_and_the_last_result() {
    use ServiceFact::{Absent, Present, Unread};
    let state = |facts: &Facts, pending, last| automation_state(facts, pending, last);
    assert_eq!(
        state(&facts(Present, Absent, Absent, Absent), false, None),
        PermissionState::NotRequired
    );
    assert_eq!(
        state(&facts(Unread, Unread, Absent, Present), false, None),
        PermissionState::Unknown
    );
    assert_eq!(
        state(&facts(Absent, Absent, Absent, Present), false, None),
        PermissionState::Granted
    );
    let none = facts(Absent, Absent, Absent, Absent);
    let PermissionState::Denied { suggestion } = state(&none, true, None) else {
        panic!("a pending request is not a grant");
    };
    assert!(suggestion.contains("answer the desktop's dialog"));
    let PermissionState::Denied { suggestion } =
        state(&none, false, Some(ConsentResult::NotPersisted))
    else {
        panic!("no grant is a denial");
    };
    assert!(suggestion.contains("permissions --request") && suggestion.contains("remember"));
}

#[test]
fn a_result_is_kept_until_the_next_request_clears_it() {
    let dir = scratch("result");
    assert_eq!(read_result(&dir), None);
    write_result(&dir, ConsentResult::Refused).unwrap();
    assert_eq!(read_result(&dir), Some(ConsentResult::Refused));
    clear_result(&dir);
    assert_eq!(read_result(&dir), None);
}
