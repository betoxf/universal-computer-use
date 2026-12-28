use super::*;
use crate::typing::echo_observation::FieldSnapshot;
use std::ops::Range;

fn baseline() -> Baseline {
    Baseline {
        original: String::new(),
        prefix: String::new(),
        suffix: String::new(),
        collapsed: true,
        selection_known: true,
    }
}

fn readable(value: &str, selection: Option<Range<usize>>) -> FieldObservation {
    FieldObservation::Readable(FieldSnapshot {
        value: value.to_owned(),
        selection,
    })
}

fn sent(action: EchoAction<'_>) -> (String, ChunkAttempt) {
    match action {
        EchoAction::Send { text, attempt, .. } => (text.to_owned(), attempt),
        other => panic!("expected a send, got {other:?}"),
    }
}

fn finished(action: EchoAction<'_>) -> TypingReport {
    match action {
        EchoAction::Finish(report) => report,
        other => panic!("expected a finish, got {other:?}"),
    }
}

#[test]
fn two_chunks_confirm_in_order() {
    let text = "a".repeat(40);
    let mut typing = EchoTyping::new(&text, baseline());

    let (chunk, attempt) = sent(typing.begin());
    assert_eq!(chunk, "a".repeat(32));
    assert_eq!(attempt, ChunkAttempt::Initial);
    let _ = typing.on_sent(0);
    let (chunk, attempt) =
        sent(typing.on_observed(&readable(&"a".repeat(32), Some(32..32)), 1, false));
    assert_eq!(chunk, "a".repeat(8));
    assert_eq!(attempt, ChunkAttempt::Initial);
    let _ = typing.on_sent(10);
    let report = finished(typing.on_observed(&readable(&"a".repeat(40), Some(40..40)), 11, false));

    assert_eq!(
        report,
        TypingReport {
            chunks: 2,
            confirmed_units: 40,
            p50_echo_ms: Some(1),
            evidence: TypingEvidence::Confirmed,
        }
    );
}

#[test]
fn one_tail_retype_recovers_the_chunk() {
    let mut typing = EchoTyping::new("abcdefghij", baseline());

    let (chunk, _) = sent(typing.begin());
    assert_eq!(chunk, "abcdefghij");
    let _ = typing.on_sent(0);
    let (tail, attempt) = sent(typing.on_observed(&readable("abcdefg", Some(7..7)), 10, true));
    assert_eq!(tail, "hij");
    assert_eq!(attempt, ChunkAttempt::Retry);
    let _ = typing.on_sent(11);
    let report = finished(typing.on_observed(&readable("abcdefghij", Some(10..10)), 20, true));

    assert_eq!(
        report,
        TypingReport {
            chunks: 1,
            confirmed_units: 10,
            p50_echo_ms: None,
            evidence: TypingEvidence::Confirmed,
        }
    );
}

#[test]
fn a_persistent_drop_reports_sent_chunks_and_units() {
    let mut typing = EchoTyping::new("abcdefghij", baseline());

    let _ = typing.begin();
    let _ = typing.on_sent(0);
    let _ = sent(typing.on_observed(&readable("abcdefg", Some(7..7)), 10, true));
    let _ = typing.on_sent(11);
    let report = finished(typing.on_observed(&readable("abcdefghi", Some(9..9)), 20, true));

    assert_eq!(
        report,
        TypingReport {
            chunks: 1,
            confirmed_units: 9,
            p50_echo_ms: None,
            evidence: TypingEvidence::Dropped {
                requested_units: 10
            },
        }
    );
}

#[test]
fn an_autocorrect_rewrite_is_contradicted_without_a_retry() {
    let mut typing = EchoTyping::new("teh", baseline());

    let _ = typing.begin();
    let _ = typing.on_sent(0);
    let report = finished(typing.on_observed(&readable("the", Some(3..3)), 1, false));

    assert_eq!(
        report,
        TypingReport {
            chunks: 1,
            confirmed_units: 0,
            p50_echo_ms: None,
            evidence: TypingEvidence::Contradicted,
        }
    );
}

#[test]
fn p50_is_the_median_of_initial_confirmations() {
    let text = "a".repeat(70);
    let mut typing = EchoTyping::new(&text, baseline());
    let latencies = [(0_u64, 0_u64, 32_usize), (10, 20, 64), (30, 60, 70)];

    let _ = typing.begin();
    let mut report = None;
    for (sent_at, observed_at, units) in latencies {
        let _ = typing.on_sent(sent_at);
        match typing.on_observed(
            &readable(&"a".repeat(units), Some(units..units)),
            observed_at,
            false,
        ) {
            EchoAction::Finish(finished) => report = Some(finished),
            action => assert!(matches!(action, EchoAction::Send { .. })),
        }
    }
    let report = report.expect("finished");

    assert_eq!(report.p50_echo_ms, Some(10));
    assert_eq!(report.confirmed_units, 70);
    assert_eq!(report.chunks, 3);
}

#[test]
fn empty_text_confirms_zero_chunks() {
    let mut typing = EchoTyping::new("", baseline());

    let report = finished(typing.begin());

    assert_eq!(
        report,
        TypingReport {
            chunks: 0,
            confirmed_units: 0,
            p50_echo_ms: None,
            evidence: TypingEvidence::Confirmed,
        }
    );
}

#[test]
fn caret_moved_away_after_first_chunk_contradicts_instead_of_sending_second_chunk() {
    let text = "a".repeat(40);
    let mut typing = EchoTyping::new(&text, baseline());
    let _ = typing.begin();
    let _ = typing.on_sent(0);

    let pending = typing.on_observed(&readable(&"a".repeat(32), Some(0..0)), 5, false);
    assert!(matches!(pending, EchoAction::Observe { index: 0 }));

    let report = finished(typing.on_observed(&readable(&"a".repeat(32), Some(0..0)), 400, true));
    assert_eq!(report.evidence, TypingEvidence::Contradicted);
    assert_eq!(report.chunks, 1);
    assert_eq!(report.confirmed_units, 32);
}

#[test]
fn operation_deadline_during_retry_preserves_observed_prefix_units() {
    let mut typing = EchoTyping::new("abcdefghij", baseline());
    let _ = typing.begin();
    let _ = typing.on_sent(0);
    let _ = sent(typing.on_observed(&readable("abcdefg", Some(7..7)), 400, true));

    let report = typing.operation_deadline_report();
    assert_eq!(report.confirmed_units, 7);
    assert_eq!(
        report.evidence,
        TypingEvidence::Dropped {
            requested_units: 10
        }
    );
}

#[test]
fn unavailable_after_partial_observation_keeps_observed_units() {
    let mut typing = EchoTyping::new("abcdefghij", baseline());
    let _ = typing.begin();
    let _ = typing.on_sent(0);
    let pending = typing.on_observed(&readable("abcdefg", Some(7..7)), 10, false);
    assert!(matches!(pending, EchoAction::Observe { index: 0 }));

    let report = finished(typing.on_observed(&FieldObservation::Unavailable, 20, false));
    assert_eq!(report.evidence, TypingEvidence::Unavailable);
    assert_eq!(report.confirmed_units, 7);
}
