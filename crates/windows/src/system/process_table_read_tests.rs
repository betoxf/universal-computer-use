use super::*;

const ENDS: [PassEnd; 5] = [
    PassEnd::Complete,
    PassEnd::Truncated(ERROR_BAD_LENGTH),
    PassEnd::Truncated(5),
    PassEnd::SnapshotFailed(ERROR_BAD_LENGTH),
    PassEnd::SnapshotFailed(5),
];

#[test]
fn only_error_no_more_files_ends_a_pass_as_complete() {
    for code in 0..=1_000u32 {
        let state = ReadState::Reading
            .advance(ReadEvent::Row)
            .advance(ReadEvent::End(code));
        let expected = if code == ERROR_NO_MORE_FILES {
            ReadState::Complete
        } else {
            ReadState::Truncated(code)
        };
        assert_eq!(state, expected, "code {code}");
    }
}

fn every_sequence(length: usize) -> Vec<Vec<PassEnd>> {
    let mut sequences = vec![Vec::new()];
    for _ in 0..length {
        sequences = sequences
            .into_iter()
            .flat_map(|prefix| {
                ENDS.iter().map(move |end| {
                    let mut next = prefix.clone();
                    next.push(*end);
                    next
                })
            })
            .collect();
    }
    sequences
}

#[test]
fn every_pass_sequence_up_to_the_attempt_limit_keeps_the_read_properties() {
    let mut checked = 0usize;
    for sequence in every_sequence(READ_ATTEMPTS) {
        let mut calls = 0usize;
        let verdict = read_until_complete(|| {
            let end = sequence[calls];
            calls += 1;
            (end, calls)
        });
        checked += 1;
        assert!(calls <= READ_ATTEMPTS);
        let first_stop = sequence
            .iter()
            .position(|end| *end == PassEnd::Complete || !is_retryable(*end));
        match (verdict, first_stop) {
            (ReadVerdict::Table(_), Some(index)) => {
                assert_eq!(sequence[index], PassEnd::Complete, "{sequence:?}");
                assert_eq!(calls, index + 1);
            }
            (ReadVerdict::Failed { end, attempts }, Some(index)) => {
                assert_ne!(sequence[index], PassEnd::Complete, "{sequence:?}");
                assert_eq!(end, sequence[index]);
                assert_eq!(attempts, index + 1);
            }
            (ReadVerdict::Failed { end, attempts }, None) => {
                assert_eq!(attempts, READ_ATTEMPTS);
                assert_eq!(end, sequence[READ_ATTEMPTS - 1]);
            }
            (ReadVerdict::Table(_), None) => panic!("a table from {sequence:?}"),
        }
    }
    assert_eq!(checked, ENDS.len().pow(READ_ATTEMPTS as u32));
}

#[test]
fn a_truncated_pass_followed_by_a_complete_pass_returns_the_complete_table() {
    let mut passes = vec![
        (PassEnd::Truncated(ERROR_BAD_LENGTH), "partial"),
        (PassEnd::Complete, "whole"),
    ]
    .into_iter();
    let verdict = read_until_complete(|| passes.next().expect("a pass"));
    assert_eq!(verdict, ReadVerdict::Table("whole"));
}
