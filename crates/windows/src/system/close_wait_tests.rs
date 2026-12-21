use super::*;
use agent_desktop_core::{DeliveryDisposition, ErrorCode};

fn sights() -> Vec<CloseSight> {
    vec![
        CloseSight::Gone,
        CloseSight::Alive,
        CloseSight::Expired { sheets: 0 },
        CloseSight::Expired { sheets: 2 },
    ]
}

#[test]
fn every_state_and_sight_pair_has_the_designed_next_state() {
    use CloseSight::*;
    use CloseWait::*;
    let table = [
        (Waiting, Gone, Exited),
        (Waiting, Alive, Waiting),
        (Waiting, Expired { sheets: 0 }, TimedOut),
        (Waiting, Expired { sheets: 2 }, Blocked),
        (Exited, Gone, Exited),
        (Exited, Alive, Exited),
        (Exited, Expired { sheets: 0 }, Exited),
        (Exited, Expired { sheets: 2 }, Exited),
        (Blocked, Gone, Blocked),
        (Blocked, Alive, Blocked),
        (Blocked, Expired { sheets: 0 }, Blocked),
        (Blocked, Expired { sheets: 2 }, Blocked),
        (TimedOut, Gone, TimedOut),
        (TimedOut, Alive, TimedOut),
        (TimedOut, Expired { sheets: 0 }, TimedOut),
        (TimedOut, Expired { sheets: 2 }, TimedOut),
    ];
    assert_eq!(table.len(), 4 * sights().len());
    for (state, sight, expected) in table {
        assert_eq!(state.advance(sight), expected, "{state:?} + {sight:?}");
    }
}

#[test]
fn no_sight_sequence_reports_an_exit_the_process_did_not_make() {
    let mut checked = 0usize;
    let all = sights();
    for length in 1..=5usize {
        let mut sequences: Vec<Vec<CloseSight>> = vec![Vec::new()];
        for _ in 0..length {
            sequences = sequences
                .into_iter()
                .flat_map(|prefix| {
                    all.iter().map(move |sight| {
                        let mut next = prefix.clone();
                        next.push(*sight);
                        next
                    })
                })
                .collect();
        }
        for sequence in sequences {
            let mut state = CloseWait::Waiting;
            for sight in &sequence {
                state = state.advance(*sight);
            }
            let saw_gone_first = sequence
                .iter()
                .find(|sight| !matches!(sight, CloseSight::Alive))
                .is_some_and(|sight| matches!(sight, CloseSight::Gone));
            assert_eq!(state == CloseWait::Exited, saw_gone_first, "{sequence:?}");
            checked += 1;
        }
    }
    assert_eq!(checked, (1..=5).map(|n| 4usize.pow(n)).sum::<usize>());
}

fn sheet(id: &str, title: &str) -> SurfaceInfo {
    SurfaceInfo {
        id: id.to_string(),
        kind: "sheet".to_string(),
        title: Some(title.to_string()),
        item_count: None,
        unclassified: Vec::new(),
    }
}

#[test]
fn an_open_sheet_is_named_and_the_wait_is_never_called_an_exit() {
    let timeout = AdapterError::timeout("Operation exceeded its deadline");
    let error = unexited_error(
        timeout,
        "notepad.exe",
        ProcessId::new(42),
        false,
        &[sheet("w-1", "Notepad")],
    );
    assert_eq!(error.code, ErrorCode::Timeout);
    assert_eq!(
        error.disposition.delivery(),
        DeliveryDisposition::DeliveredUnverified
    );
    let details = error.details.expect("details");
    assert_eq!(details["cause"], "dialog_pending");
    assert_eq!(details["sheets"][0]["id"], "w-1");
    assert_eq!(details["sheets"][0]["title"], "Notepad");
    assert_eq!(details["pid"], 42);
    assert!(
        error
            .suggestion
            .is_some_and(|s| s.contains("list-surfaces"))
    );
}

#[cfg(target_os = "windows")]
#[test]
fn a_spent_inherited_deadline_still_lets_the_sheet_probe_name_the_dialog() {
    use agent_desktop_core::CommandContext;

    let context = CommandContext::default()
        .with_inherited_deadline(Deadline::detached_after(0).expect("a spent deadline"));
    let scope = context.command_scope("close-app").expect("a command scope");
    let sheets = sheets_under_probe(sheet_probe_deadline(), |probe| {
        probe.ensure_remaining()?;
        Ok(vec![sheet("w-1", "Notepad")])
    });
    let error = unexited_error(
        Deadline::detached_after(0)
            .expect("a spent deadline")
            .timeout_error(),
        "notepad.exe",
        ProcessId::new(42),
        false,
        &sheets,
    );
    drop(scope);

    assert_eq!(sheets.len(), 1, "the probe must still read the open dialog");
    let details = error.details.expect("details");
    assert_eq!(details["cause"], "dialog_pending");
}

#[test]
fn a_faulted_dialog_read_counts_as_a_pending_dialog() {
    let faulted = SurfaceInfo {
        id: "w-9".to_string(),
        kind: "window".to_string(),
        title: Some("Notepad".to_string()),
        item_count: None,
        unclassified: vec!["sheet".to_string()],
    };
    let plain_window = SurfaceInfo {
        unclassified: Vec::new(),
        ..faulted.clone()
    };
    assert!(is_pending_dialog(&faulted));
    assert!(is_pending_dialog(&sheet("w-1", "Notepad")));
    assert!(!is_pending_dialog(&plain_window));
}
