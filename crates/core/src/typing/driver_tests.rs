use super::{Clock, EchoTransport, execute_with_clock};
use crate::typing::chunks::{chunks, prefix_by_utf16, utf16_len};
use crate::typing::echo_observation::{FieldObservation, FieldSnapshot};
use crate::typing::echo_typing::{TypingEvidence, TypingReport};
use crate::{AdapterError, Deadline};
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

struct FakeClock {
    now: Rc<Cell<u64>>,
}

impl Clock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.now.get()
    }

    fn sleep_ms(&mut self, ms: u64) {
        self.now.set(self.now.get().saturating_add(ms));
    }
}

struct Simulated {
    now: Rc<Cell<u64>>,
    value: String,
    selection: Option<Range<usize>>,
    value_only: bool,
    pending: Option<(String, Option<Range<usize>>, u64)>,
    stall_every: usize,
    stall_ms: u64,
    chars_sent: usize,
    sends: usize,
    drop: Option<(usize, usize)>,
    rewrite: Option<&'static str>,
    normalize_newlines: bool,
    unreadable: bool,
    unreadable_after: Option<usize>,
}

impl Simulated {
    fn new(now: Rc<Cell<u64>>, value: &str, selection: Option<Range<usize>>) -> Self {
        Self {
            now,
            value: value.to_owned(),
            selection,
            value_only: false,
            pending: None,
            stall_every: 0,
            stall_ms: 0,
            chars_sent: 0,
            sends: 0,
            drop: None,
            rewrite: None,
            normalize_newlines: false,
            unreadable: false,
            unreadable_after: None,
        }
    }

    fn at_start(now: Rc<Cell<u64>>) -> Self {
        Self::new(now, "", Some(0..0))
    }

    fn stalling(mut self, every: usize, ms: u64) -> Self {
        self.stall_every = every;
        self.stall_ms = ms;
        self
    }

    fn dropping(mut self, units: usize, times: usize) -> Self {
        self.drop = Some((units, times));
        self
    }

    fn rewriting(mut self, text: &'static str) -> Self {
        self.rewrite = Some(text);
        self
    }

    fn normalizing(mut self) -> Self {
        self.normalize_newlines = true;
        self
    }

    fn value_only(mut self) -> Self {
        self.value_only = true;
        self.selection = None;
        self
    }

    fn unreadable(mut self) -> Self {
        self.unreadable = true;
        self
    }

    fn unreadable_after(mut self, sends: usize) -> Self {
        self.unreadable_after = Some(sends);
        self
    }

    fn latency(&mut self, text: &str) -> u64 {
        if self.stall_every == 0 {
            return 0;
        }
        let start = self.chars_sent;
        let count = text.chars().count();
        self.chars_sent += count;
        let delayed = (start..start + count).any(|index| (index + 1) % self.stall_every == 0);
        if delayed { self.stall_ms } else { 0 }
    }

    fn applied(&mut self, text: &str) -> String {
        if let Some(rewrite) = self.rewrite {
            return rewrite.to_owned();
        }
        let mut applied = text.to_owned();
        if let Some((units, remaining)) = self.drop.as_mut()
            && *remaining > 0
        {
            *remaining -= 1;
            let keep = utf16_len(&applied).saturating_sub(*units);
            applied = prefix_by_utf16(&applied, keep).unwrap_or("").to_owned();
        }
        if self.normalize_newlines {
            applied = applied.replace("\r\n", "\n").replace('\n', "\r\n");
        }
        applied
    }
}

impl EchoTransport for Simulated {
    fn send(&mut self, text: &str) -> Result<(), AdapterError> {
        self.sends += 1;
        let applied = self.applied(text);
        let (value, selection) = match self.selection.clone() {
            Some(range) => {
                let units: Vec<u16> = self.value.encode_utf16().collect();
                let inserted: Vec<u16> = applied.encode_utf16().collect();
                let caret = range.start + inserted.len();
                let mut next = units[..range.start].to_vec();
                next.extend_from_slice(&inserted);
                next.extend_from_slice(&units[range.end..]);
                (
                    String::from_utf16(&next).expect("valid UTF-16"),
                    Some(caret..caret),
                )
            }
            None => {
                let next = format!("{}{}", self.value, applied);
                let caret = utf16_len(&next);
                (
                    next,
                    if self.value_only {
                        None
                    } else {
                        Some(caret..caret)
                    },
                )
            }
        };
        let latency = self.latency(text);
        self.pending = Some((value, selection, self.now.get() + latency));
        if self.unreadable_after == Some(self.sends) {
            self.unreadable = true;
        }
        Ok(())
    }

    fn observe(&mut self) -> FieldObservation {
        if self.unreadable {
            return FieldObservation::Unavailable;
        }
        if let Some((value, selection, visible_at)) = self.pending.take() {
            if self.now.get() >= visible_at {
                self.value = value;
                self.selection = selection;
            } else {
                self.pending = Some((value, selection, visible_at));
            }
        }
        FieldObservation::Readable(FieldSnapshot {
            value: self.value.clone(),
            selection: self.selection.clone(),
        })
    }
}

fn run(transport: &mut Simulated, text: &str, timeout_ms: u64) -> TypingReport {
    let mut clock = FakeClock {
        now: transport.now.clone(),
    };
    execute_with_clock(
        text,
        Deadline::after(timeout_ms).expect("deadline"),
        transport,
        &mut clock,
    )
    .expect("echo run")
}

fn mixed_text() -> String {
    let mut text = String::new();
    while text.chars().count() < 2000 {
        text.push('a');
        text.push('漢');
        text.push('😀');
    }
    text.chars().take(2000).collect()
}

#[test]
fn mixed_2000_char_text_confirms_every_unit() {
    let now = Rc::new(Cell::new(0));
    let text = mixed_text();
    let mut transport = Simulated::at_start(now).stalling(7, 30);

    let report = run(&mut transport, &text, 60_000);

    assert_eq!(report.evidence, TypingEvidence::Confirmed);
    assert_eq!(report.chunks, chunks(&text).len());
    assert_eq!(report.confirmed_units, utf16_len(&text));
    assert_eq!(report.p50_echo_ms, Some(44));
    assert_eq!(transport.value, text);
}

#[test]
fn multi_chunk_crlf_confirms_with_the_field_spelling() {
    let now = Rc::new(Cell::new(0));
    let text = "a\nb\n".repeat(20);
    let mut transport = Simulated::at_start(now).normalizing();

    let report = run(&mut transport, &text, 60_000);

    assert_eq!(report.evidence, TypingEvidence::Confirmed);
    assert_eq!(report.confirmed_units, utf16_len(&text));
    assert_eq!(transport.value, text.replace('\n', "\r\n"));
}

#[test]
fn a_partial_drop_is_retyped_once() {
    let now = Rc::new(Cell::new(0));
    let mut transport = Simulated::at_start(now).dropping(3, 1);

    let report = run(&mut transport, "abcdefghij", 60_000);

    assert_eq!(report.evidence, TypingEvidence::Confirmed);
    assert_eq!(report.confirmed_units, 10);
    assert_eq!(transport.value, "abcdefghij");
    assert_eq!(transport.sends, 2);
}

#[test]
fn a_persistent_drop_reports_sent_chunks_and_units() {
    let now = Rc::new(Cell::new(0));
    let mut transport = Simulated::at_start(now).dropping(1, usize::MAX);

    let report = run(&mut transport, "abcdefghij", 60_000);

    assert_eq!(
        report.evidence,
        TypingEvidence::Dropped {
            requested_units: 10
        }
    );
    assert_eq!(report.chunks, 1);
    assert_eq!(report.confirmed_units, 9);
    assert_eq!(transport.sends, 2);
}

#[test]
fn an_autocorrect_rewrite_is_contradicted() {
    let now = Rc::new(Cell::new(0));
    let mut transport = Simulated::at_start(now).rewriting("HELLO");

    let report = run(&mut transport, "hello", 60_000);

    assert_eq!(report.evidence, TypingEvidence::Contradicted);
    assert_eq!(report.chunks, 1);
    assert_eq!(transport.sends, 1);
}

#[test]
fn an_unreadable_field_reports_no_sent_chunks() {
    let now = Rc::new(Cell::new(0));
    let mut transport = Simulated::at_start(now).unreadable();

    let report = run(&mut transport, "hello", 60_000);

    assert_eq!(report.evidence, TypingEvidence::Unavailable);
    assert_eq!(report.chunks, 0);
    assert_eq!(report.confirmed_units, 0);
    assert_eq!(report.p50_echo_ms, None);
    assert_eq!(transport.sends, 0);
}

#[test]
fn a_field_that_becomes_unreadable_keeps_its_sent_chunk_count() {
    let now = Rc::new(Cell::new(0));
    let mut transport = Simulated::at_start(now).unreadable_after(2);
    let text = "a".repeat(40);

    let report = run(&mut transport, &text, 60_000);

    assert_eq!(report.evidence, TypingEvidence::Unavailable);
    assert_eq!(report.chunks, 2);
    assert_eq!(report.confirmed_units, 32);
    assert_eq!(transport.sends, 2);
}

#[test]
fn a_zero_match_at_the_caret_is_retyped_once() {
    let now = Rc::new(Cell::new(0));
    let mut transport = Simulated::at_start(now).dropping(5, 1);

    let report = run(&mut transport, "hello", 60_000);

    assert_eq!(report.evidence, TypingEvidence::Confirmed);
    assert_eq!(report.confirmed_units, 5);
    assert_eq!(transport.value, "hello");
    assert_eq!(transport.sends, 2);
}

#[test]
fn a_zero_match_in_a_value_only_field_is_not_retyped() {
    let now = Rc::new(Cell::new(0));
    let mut transport = Simulated::at_start(now).value_only().dropping(5, 1);

    let report = run(&mut transport, "hello", 60_000);

    assert_eq!(
        report.evidence,
        TypingEvidence::Dropped { requested_units: 5 }
    );
    assert_eq!(report.chunks, 1);
    assert_eq!(report.confirmed_units, 0);
    assert_eq!(transport.sends, 1);
}

#[test]
fn the_operation_deadline_stops_a_silent_field() {
    let now = Rc::new(Cell::new(0));
    let mut transport = Simulated::at_start(now).stalling(1, 5_000);

    let report = run(&mut transport, "hello", 20);

    assert_eq!(
        report.evidence,
        TypingEvidence::Dropped { requested_units: 5 }
    );
    assert_eq!(report.chunks, 1);
    assert_eq!(report.confirmed_units, 0);
}

#[test]
fn a_mid_field_caret_inserts_at_the_caret() {
    let now = Rc::new(Cell::new(0));
    let mut transport = Simulated::new(now, "hello world", Some(5..5));

    let report = run(&mut transport, "big ", 60_000);

    assert_eq!(report.evidence, TypingEvidence::Confirmed);
    assert_eq!(transport.value, "hellobig  world");
}

#[test]
fn a_selection_is_replaced() {
    let now = Rc::new(Cell::new(0));
    let mut transport = Simulated::new(now, "hello world", Some(6..11));

    let report = run(&mut transport, "there", 60_000);

    assert_eq!(report.evidence, TypingEvidence::Confirmed);
    assert_eq!(transport.value, "hello there");
}
