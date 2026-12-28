use agent_desktop_core::typing::{
    EchoTransport, FieldObservation, FieldSnapshot, TypingEvidence, execute,
};
use agent_desktop_core::{Deadline, DeliveryDisposition, ErrorCode};

use crate::input::keyboard_send_fake_sink as key_sink;
use crate::system::test_support::test_time::deadline;

use agent_desktop_core::actions::TypingMode;

use agent_desktop_core::typing::TypingReport;

use super::{FieldReader, WindowsEchoTransport, observed_nothing, paces_with_echo};

/// The text the fake sink has pressed so far, decoded from its key-down events
/// rather than counted.
fn posted_text() -> String {
    let units: Vec<u16> = key_sink::recorded()
        .iter()
        .filter_map(|event| event.pressed_unit())
        .collect();
    String::from_utf16(&units).expect("the sink posts well-formed UTF-16")
}

/// A field that echoes what reached it, so the readback is built from the
/// events the transport actually posted.
struct EchoingField;

impl FieldReader for EchoingField {
    fn read(&mut self, _deadline: Deadline, _limit: usize) -> FieldObservation {
        let value = posted_text();
        let caret = value.encode_utf16().count();
        FieldObservation::Readable(FieldSnapshot {
            value,
            selection: Some(caret..caret),
        })
    }
}

struct SilentField;

impl FieldReader for SilentField {
    fn read(&mut self, _deadline: Deadline, _limit: usize) -> FieldObservation {
        FieldObservation::Unavailable
    }
}

#[test]
fn fixed_interval_units_never_take_the_echo_path() {
    assert!(paces_with_echo(TypingMode::EchoPaced));
    assert!(!paces_with_echo(TypingMode::FixedIntervalUnit));
    assert_eq!(TypingMode::default(), TypingMode::EchoPaced);
}

#[test]
fn a_chunk_is_posted_only_while_the_target_keeps_keyboard_focus() {
    key_sink::reset();

    let mut lost = WindowsEchoTransport::new(|| Ok(false), EchoingField, "abc", deadline(5_000))
        .expect("transport");
    let error = lost.send("abc").expect_err("focus is lost");
    assert!(key_sink::recorded().is_empty());
    assert_eq!(
        error.disposition.delivery(),
        DeliveryDisposition::NotDelivered
    );

    let mut ready = WindowsEchoTransport::new(|| Ok(true), EchoingField, "abc", deadline(5_000))
        .expect("transport");
    ready.send("abc").expect("a focused send is delivered");
    assert_eq!(posted_text(), "abc");
}

#[test]
fn an_expired_deadline_is_caught_after_the_focus_check() {
    key_sink::reset();
    let mut transport = WindowsEchoTransport::new(
        || {
            std::thread::sleep(std::time::Duration::from_millis(40));
            Ok(true)
        },
        EchoingField,
        "abc",
        deadline(20),
    )
    .expect("transport");

    let error = transport.send("abc").expect_err("the budget ran out");

    assert_eq!(error.code, ErrorCode::Timeout);
    assert_eq!(
        error.disposition.delivery(),
        DeliveryDisposition::NotDelivered
    );
    assert_eq!(
        error.details.expect("progress details")["delivered_chunks"],
        0
    );
    assert!(key_sink::recorded().is_empty());
}

#[test]
fn a_focus_loss_after_a_first_batch_reports_partial_delivery() {
    key_sink::reset();
    let text = "x".repeat(64);
    let mut focus_checks = 0;
    let mut transport = WindowsEchoTransport::new(
        || {
            focus_checks += 1;
            Ok(focus_checks == 1)
        },
        EchoingField,
        &text,
        deadline(5_000),
    )
    .expect("transport");

    transport.send(&text[..32]).expect("the first batch lands");
    let error = transport.send(&text[32..]).expect_err("focus moved away");

    assert_eq!(
        error.disposition.delivery(),
        DeliveryDisposition::DeliveredUnverified
    );
    let details = error.details.expect("progress details");
    assert_eq!(details["delivered_chunks"], 1);
    assert_eq!(details["total_chunks"], 2);
    assert_eq!(posted_text(), text[..32]);
}

#[test]
fn the_read_limit_grows_by_the_request_length_once_text_is_sent() {
    let text = "y".repeat(80);
    let mut transport =
        WindowsEchoTransport::new(|| Ok(true), EchoingField, &text, deadline(5_000))
            .expect("transport");

    let baseline = transport.read_limit();
    transport.send(&text[..32]).expect("a batch lands");

    assert_eq!(
        transport.read_limit(),
        baseline + text.encode_utf16().count()
    );
}

#[test]
fn only_a_failed_baseline_counts_as_nothing_observed() {
    let report = |chunks, evidence| TypingReport {
        chunks,
        confirmed_units: 0,
        p50_echo_ms: None,
        evidence,
    };

    assert!(observed_nothing(&report(0, TypingEvidence::Unavailable)));
    assert!(!observed_nothing(&report(2, TypingEvidence::Unavailable)));
    assert!(!observed_nothing(&report(0, TypingEvidence::Confirmed)));
    assert!(!observed_nothing(&report(
        1,
        TypingEvidence::Dropped { requested_units: 3 }
    )));
}

#[test]
fn a_field_that_shows_every_chunk_confirms_the_whole_text() {
    key_sink::reset();
    let text = "the quick brown fox jumps over the lazy dog";
    let mut transport = WindowsEchoTransport::new(|| Ok(true), EchoingField, text, deadline(5_000))
        .expect("transport");

    let report = execute(text, deadline(5_000), &mut transport).expect("run");

    assert_eq!(report.evidence, TypingEvidence::Confirmed);
    assert_eq!(posted_text(), text);
}

#[test]
fn a_crlf_pair_confirms_through_the_one_line_break_that_was_posted() {
    key_sink::reset();
    let text = "a\r\nb";
    let mut transport = WindowsEchoTransport::new(|| Ok(true), EchoingField, text, deadline(5_000))
        .expect("transport");

    let report = execute(text, deadline(5_000), &mut transport).expect("run");

    assert_eq!(report.evidence, TypingEvidence::Confirmed);
    assert_eq!(posted_text(), "a\rb");
}

#[test]
fn a_field_that_never_answers_leaves_echo_typing_unavailable() {
    key_sink::reset();
    let text = "abc";
    let mut transport = WindowsEchoTransport::new(|| Ok(true), SilentField, text, deadline(5_000))
        .expect("transport");

    let report = execute(text, deadline(5_000), &mut transport).expect("run");

    assert_eq!(report.evidence, TypingEvidence::Unavailable);
    assert_eq!(report.chunks, 0);
    assert!(key_sink::recorded().is_empty());
}
