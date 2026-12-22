use super::*;
use agent_desktop_core::ErrorCode;

fn same(a: &i32, b: &i32) -> bool {
    a == b
}

#[test]
fn a_listed_window_is_not_read_again_for_its_role() {
    let outside = current_outside(
        &[1],
        |_| Ok(Some(1)),
        |_| panic!("a listed window needs no role read"),
        same,
    )
    .unwrap();
    assert!(outside.is_empty());
}

#[test]
fn an_element_that_is_not_a_window_is_left_out() {
    let outside = current_outside(&[1], |_| Ok(Some(2)), |_| Ok(false), same).unwrap();
    assert!(outside.is_empty());
}

#[test]
fn a_failed_read_does_not_return_a_partial_list() {
    let error = current_outside(
        &[1],
        |_| Err(AdapterError::new(ErrorCode::PermDenied, "unavailable")),
        |_| Ok(true),
        same,
    )
    .unwrap_err();
    assert_eq!(error.code, ErrorCode::PermDenied);
}

#[test]
fn a_failed_role_read_is_reported() {
    let error = current_outside(
        &[1],
        |_| Ok(Some(2)),
        |_| Err(AdapterError::timeout("window role")),
        same,
    )
    .unwrap_err();
    assert_eq!(error.code, ErrorCode::Timeout);
}

#[test]
fn every_listed_main_focused_combination_returns_exactly_the_unlisted_windows() {
    let ids = [None, Some(1), Some(2), Some(3)];
    let mut checked = 0;
    for listed in [vec![], vec![1], vec![1, 2]] {
        for main in ids {
            for focused in ids {
                let outside = current_outside(
                    &listed,
                    |attribute| {
                        Ok(if attribute == "AXMainWindow" {
                            main
                        } else {
                            focused
                        })
                    },
                    |_| Ok(true),
                    same,
                )
                .unwrap();
                let mut expected = Vec::new();
                for candidate in [main, focused].into_iter().flatten() {
                    if !listed.contains(&candidate) && !expected.contains(&candidate) {
                        expected.push(candidate);
                    }
                }
                assert_eq!(outside, expected, "{listed:?} {main:?} {focused:?}");
                checked += 1;
            }
        }
    }
    assert_eq!(checked, 48);
}

fn pick(
    windows: &[(Option<i64>, bool)],
    duplicates: DuplicateWindows,
) -> Result<Vec<(Option<i64>, bool)>, AdapterError> {
    numbered(
        windows,
        42,
        duplicates,
        |window| Ok(window.0),
        |window| Ok(window.1),
    )
}

#[test]
fn reject_refuses_two_windows_with_one_number() {
    let two = [(Some(42), true), (Some(42), true)];
    let error = pick(&two, DuplicateWindows::Reject).unwrap_err();
    assert_eq!(error.code, ErrorCode::AmbiguousTarget);
    let details = error.details.unwrap();
    assert_eq!(details["kind"], "source_window_number_ambiguous");
    assert_eq!(details["candidate_count"], 2);
}

#[test]
fn an_element_that_is_not_a_window_never_counts() {
    let mixed = [(Some(42), false), (Some(42), true)];
    for duplicates in [DuplicateWindows::Reject, DuplicateWindows::KeepAll] {
        assert_eq!(pick(&mixed, duplicates).unwrap(), vec![(Some(42), true)]);
    }
}

#[test]
fn a_failed_number_read_is_reported_not_skipped() {
    let error = numbered(
        &[1_i32],
        42,
        DuplicateWindows::KeepAll,
        |_| Err(AdapterError::permission_denied()),
        |_| Ok(true),
    )
    .unwrap_err();
    assert_eq!(error.code, ErrorCode::PermDenied);
}

#[test]
fn every_list_of_up_to_four_windows_matches_the_oracle_under_both_policies() {
    let kinds = [
        (None, true),
        (Some(7), true),
        (Some(42), true),
        (Some(42), false),
    ];
    let mut checked = 0;
    for length in 0..=4_u32 {
        for code in 0..kinds.len().pow(length) {
            let windows: Vec<(Option<i64>, bool)> = (0..length as usize)
                .map(|at| kinds[code / kinds.len().pow(at as u32) % kinds.len()])
                .collect();
            let oracle = windows
                .iter()
                .filter(|window| window.0 == Some(42) && window.1)
                .count();
            assert_eq!(
                pick(&windows, DuplicateWindows::KeepAll).unwrap().len(),
                oracle
            );
            match pick(&windows, DuplicateWindows::Reject) {
                Ok(matched) => assert!(oracle <= 1 && matched.len() == oracle),
                Err(error) => {
                    assert!(oracle > 1);
                    assert_eq!(error.code, ErrorCode::AmbiguousTarget);
                }
            }
            checked += 1;
        }
    }
    assert_eq!(checked, 1 + 4 + 16 + 64 + 256);
}
