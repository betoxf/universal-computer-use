use super::*;
use crate::system::window::cg_window::tests::{record, scoped_records, window_dictionary};
use agent_desktop_core::ErrorCode;

#[test]
fn a_scope_naming_one_owner_fails_on_a_denied_owner_and_a_pid_set_does_not() {
    let pids = rustc_hash::FxHashSet::from_iter([418]);
    for scope in [WindowRecordScope::Pid(418), WindowRecordScope::Window(8)] {
        let error = admit_owner(PidOwnership::Denied, 418, scope).unwrap_err();
        assert_eq!(error.code, ErrorCode::PermDenied);
    }
    assert_eq!(
        admit_owner(PidOwnership::Denied, 418, WindowRecordScope::Pids(&pids)).unwrap(),
        PidOwnership::Denied
    );
    for scope in [WindowRecordScope::Pid(10), WindowRecordScope::Pids(&pids)] {
        assert_eq!(
            admit_owner(PidOwnership::Gone, 10, scope).unwrap(),
            PidOwnership::Gone
        );
    }
}

#[test]
fn pid_and_window_scopes_exclude_unrelated_owners_before_identity_reads() {
    for scope in [WindowRecordScope::Pid(10), WindowRecordScope::Window(7)] {
        let mut records = scoped_records(
            vec![
                window_dictionary("Target", 10, 7, true),
                window_dictionary("Other", 20, 8, true),
            ],
            scope,
        );
        let mut probed = Vec::new();
        capture_process_instances_with(&mut records, Deadline::after(1000).unwrap(), |pid| {
            probed.push(pid);
            Ok(PidOwnership::Owned(format!("instance-{pid}")))
        })
        .unwrap();

        assert_eq!(probed, [10]);
    }
}

#[test]
fn pid_set_scope_excludes_ineligible_owners_before_identity_reads() {
    let eligible = rustc_hash::FxHashSet::from_iter([10, 11]);
    let mut records = scoped_records(
        vec![
            window_dictionary("Target", 10, 7, true),
            window_dictionary("Accessory", 11, 8, true),
            window_dictionary("Protected", 418, 9, true),
        ],
        WindowRecordScope::Pids(&eligible),
    );
    let mut probed = Vec::new();

    capture_process_instances_with(&mut records, Deadline::after(1000).unwrap(), |pid| {
        probed.push(pid);
        if pid == 418 {
            Ok(PidOwnership::Denied)
        } else {
            Ok(PidOwnership::Owned(format!("instance-{pid}")))
        }
    })
    .unwrap();

    assert_eq!(probed, [10, 11]);
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].process_instance.as_deref(), Some("instance-10"));
    assert_eq!(records[1].process_instance.as_deref(), Some("instance-11"));
}

#[test]
fn capture_keeps_exactly_the_owned_windows_for_every_owner_state() {
    use PidOwnership::{Denied, Gone, Owned};
    let states = || [Owned("instance".to_string()), Denied, Gone];
    for (target_state, neighbor_state) in states().into_iter().flat_map(|target| {
        states()
            .into_iter()
            .map(move |neighbor| (target.clone(), neighbor))
    }) {
        let mut records = vec![record("Target", 10, 7, true), record("Other", 418, 8, true)];
        let want: Vec<i64> = [(7, &target_state), (8, &neighbor_state)]
            .into_iter()
            .filter(|(_, state)| matches!(state, Owned(_)))
            .map(|(number, _)| number)
            .collect();
        capture_process_instances_with(&mut records, Deadline::after(1000).unwrap(), |pid| {
            Ok(if pid == 10 {
                target_state.clone()
            } else {
                neighbor_state.clone()
            })
        })
        .unwrap();
        let kept: Vec<i64> = records.iter().map(|r| r.window_number).collect();
        assert_eq!(kept, want, "{target_state:?} then {neighbor_state:?}");
        assert!(records.iter().all(|r| r.process_instance.is_some()));
    }
}

#[test]
fn an_identity_read_error_still_fails_the_capture() {
    let mut records = vec![record("Target", 10, 7, true), record("Other", 418, 8, true)];
    let error =
        capture_process_instances_with(&mut records, Deadline::after(1000).unwrap(), |pid| {
            if pid == 418 {
                Err(AdapterError::permission_denied())
            } else {
                Ok(PidOwnership::Owned("instance-10".into()))
            }
        })
        .unwrap_err();

    assert_eq!(error.code, ErrorCode::PermDenied);
}

#[test]
fn an_app_whose_every_pid_is_denied_fails_and_any_readable_pid_passes() {
    use PidOwnership::{Denied, Gone, Owned};
    let check = |states: &[(i32, PidOwnership)]| {
        let pids = states.iter().map(|(pid, _)| *pid).collect();
        require_readable_app_owner_with(&pids, |pid| {
            Ok(states.iter().find(|(p, _)| *p == pid).unwrap().1.clone())
        })
    };
    assert_eq!(
        check(&[(1, Denied), (2, Denied)]).unwrap_err().code,
        agent_desktop_core::ErrorCode::PermDenied
    );
    assert!(check(&[(1, Denied), (2, Owned("i".into()))]).is_ok());
    assert!(check(&[(1, Denied), (2, Gone)]).is_err());
    assert!(check(&[(1, Gone)]).is_ok());
    assert!(check(&[]).is_ok());
}
