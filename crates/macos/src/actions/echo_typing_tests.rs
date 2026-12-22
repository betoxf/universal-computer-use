use super::*;
use agent_desktop_core::typing::{FieldSnapshot, execute};

#[test]
fn fixed_interval_units_never_echo() {
    assert!(should_echo(TypingMode::EchoPaced, true));
    assert!(!should_echo(TypingMode::FixedIntervalUnit, true));
    assert!(!should_echo(TypingMode::EchoPaced, false));
}

#[test]
fn only_an_unsent_unreadable_run_is_retyped() {
    let unsent = TypingReport {
        chunks: 0,
        confirmed_units: 0,
        p50_echo_ms: None,
        evidence: TypingEvidence::Unavailable,
    };
    assert!(needs_blind_send(&unsent));
    let sent = TypingReport {
        chunks: 2,
        confirmed_units: 0,
        p50_echo_ms: None,
        evidence: TypingEvidence::Unavailable,
    };
    assert!(!needs_blind_send(&sent));
    let contradicted = TypingReport {
        chunks: 1,
        confirmed_units: 0,
        p50_echo_ms: None,
        evidence: TypingEvidence::Contradicted,
    };
    assert!(!needs_blind_send(&contradicted));
}

struct Scripted {
    sent: Vec<String>,
    reads: usize,
}

impl EchoTransport for Scripted {
    fn send(&mut self, text: &str) -> Result<(), AdapterError> {
        self.sent.push(text.to_owned());
        Ok(())
    }

    fn observe(&mut self) -> FieldObservation {
        self.reads += 1;
        if self.reads == 1 {
            field("")
        } else {
            field("WRONG")
        }
    }
}

fn field(value: &str) -> FieldObservation {
    FieldObservation::Readable(FieldSnapshot {
        value: value.to_owned(),
        selection: Some(0..0),
    })
}

#[test]
fn a_contradiction_is_never_replayed() {
    let mut transport = Scripted {
        sent: Vec::new(),
        reads: 0,
    };
    let report = execute(
        "abc",
        Deadline::after(1_000).expect("deadline"),
        &mut transport,
    )
    .expect("run");

    assert_eq!(report.evidence, TypingEvidence::Contradicted);
    assert_eq!(transport.sent, vec!["abc".to_owned()]);
}
