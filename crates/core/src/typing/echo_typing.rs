//! The explicit echo-typing state machine and its report.

use super::chunks::{Chunk, chunks, utf16_len};
use super::echo_classify::{EchoClass, classify};
use super::echo_observation::{Baseline, FieldObservation};

/// How a run ended. `chunks` and `confirmed_units` in the report are the
/// sent initial chunks and the UTF-16 units they confirmed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypingEvidence {
    Confirmed,
    Contradicted,
    Dropped { requested_units: usize },
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypingReport {
    pub chunks: usize,
    pub confirmed_units: usize,
    pub p50_echo_ms: Option<u64>,
    pub evidence: TypingEvidence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChunkAttempt {
    Initial,
    Retry,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EchoState {
    Ready,
    Delivering {
        index: usize,
    },
    Awaiting {
        index: usize,
        sent_at_ms: u64,
        attempt: ChunkAttempt,
        expected: String,
        base_confirmed_in_chunk_utf16: usize,
        last_observed_in_chunk_utf16: usize,
    },
    Retyping {
        index: usize,
        missing_tail: String,
        base_confirmed_in_chunk_utf16: usize,
    },
    Finished,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EchoAction<'a> {
    Send {
        index: usize,
        text: &'a str,
        attempt: ChunkAttempt,
    },
    Observe {
        index: usize,
    },
    Finish(TypingReport),
}

pub(crate) struct EchoTyping {
    baseline: Baseline,
    chunks: Vec<Chunk>,
    state: EchoState,
    sent_chunks: usize,
    confirmed_units: usize,
    requested_units: usize,
    echo_latencies_ms: Vec<u64>,
}

impl EchoTyping {
    pub(crate) fn new(text: &str, baseline: Baseline) -> Self {
        Self {
            baseline,
            chunks: chunks(text),
            state: EchoState::Ready,
            sent_chunks: 0,
            confirmed_units: 0,
            requested_units: utf16_len(text),
            echo_latencies_ms: Vec::new(),
        }
    }

    pub(crate) fn begin(&mut self) -> EchoAction<'_> {
        if self.chunks.is_empty() {
            return self.finish(TypingEvidence::Confirmed, self.confirmed_units);
        }
        self.state = EchoState::Delivering { index: 0 };
        EchoAction::Send {
            index: 0,
            text: &self.chunks[0].text,
            attempt: ChunkAttempt::Initial,
        }
    }

    pub(crate) fn has_sent(&self) -> bool {
        self.sent_chunks > 0
    }

    pub(crate) fn on_sent(&mut self, at_ms: u64) -> EchoAction<'_> {
        match std::mem::replace(&mut self.state, EchoState::Finished) {
            EchoState::Delivering { index } => {
                self.sent_chunks += 1;
                self.state = EchoState::Awaiting {
                    index,
                    sent_at_ms: at_ms,
                    attempt: ChunkAttempt::Initial,
                    expected: self.chunks[index].text.clone(),
                    base_confirmed_in_chunk_utf16: 0,
                    last_observed_in_chunk_utf16: 0,
                };
                EchoAction::Observe { index }
            }
            EchoState::Retyping {
                index,
                missing_tail,
                base_confirmed_in_chunk_utf16,
            } => {
                self.state = EchoState::Awaiting {
                    index,
                    sent_at_ms: at_ms,
                    attempt: ChunkAttempt::Retry,
                    expected: missing_tail,
                    base_confirmed_in_chunk_utf16,
                    last_observed_in_chunk_utf16: 0,
                };
                EchoAction::Observe { index }
            }
            _ => self.finish(TypingEvidence::Unavailable, self.confirmed_units),
        }
    }

    pub(crate) fn on_observed(
        &mut self,
        observation: &FieldObservation,
        at_ms: u64,
        final_read: bool,
    ) -> EchoAction<'_> {
        let (index, sent_at_ms, attempt, expected, base, last_observed) = match self.state.clone() {
            EchoState::Awaiting {
                index,
                sent_at_ms,
                attempt,
                expected,
                base_confirmed_in_chunk_utf16,
                last_observed_in_chunk_utf16,
            } => (
                index,
                sent_at_ms,
                attempt,
                expected,
                base_confirmed_in_chunk_utf16,
                last_observed_in_chunk_utf16,
            ),
            _ => return self.finish(TypingEvidence::Unavailable, self.confirmed_units),
        };
        match classify(&self.baseline, &expected, observation, final_read) {
            EchoClass::Confirmed {
                anchor,
                confirmed_in_chunk_utf16,
                caret_at_anchor,
                selection_known,
            } => {
                let has_next = index + 1 < self.chunks.len();
                if has_next && !caret_at_anchor {
                    if final_read {
                        return self.finish(
                            TypingEvidence::Contradicted,
                            self.confirmed_units + base + confirmed_in_chunk_utf16,
                        );
                    }
                    self.record_observed(confirmed_in_chunk_utf16);
                    return EchoAction::Observe { index };
                }
                self.advance_anchor(anchor, selection_known);
                self.confirmed_units += base + confirmed_in_chunk_utf16;
                if attempt == ChunkAttempt::Initial {
                    self.echo_latencies_ms
                        .push(at_ms.saturating_sub(sent_at_ms));
                }
                self.send_next(index)
            }
            EchoClass::MissingTail {
                anchor,
                confirmed_in_chunk_utf16,
                missing_tail,
            } => match attempt {
                ChunkAttempt::Initial => {
                    self.advance_anchor(anchor, true);
                    self.state = EchoState::Retyping {
                        index,
                        missing_tail: missing_tail.clone(),
                        base_confirmed_in_chunk_utf16: confirmed_in_chunk_utf16,
                    };
                    let text = match &self.state {
                        EchoState::Retyping { missing_tail, .. } => missing_tail.as_str(),
                        _ => "",
                    };
                    EchoAction::Send {
                        index,
                        text,
                        attempt: ChunkAttempt::Retry,
                    }
                }
                ChunkAttempt::Retry => self.finish(
                    TypingEvidence::Dropped {
                        requested_units: self.requested_units,
                    },
                    self.confirmed_units + base + confirmed_in_chunk_utf16,
                ),
            },
            EchoClass::Pending {
                confirmed_in_chunk_utf16,
            } => {
                self.record_observed(confirmed_in_chunk_utf16);
                if final_read {
                    self.finish(
                        TypingEvidence::Dropped {
                            requested_units: self.requested_units,
                        },
                        self.confirmed_units + base + confirmed_in_chunk_utf16,
                    )
                } else {
                    EchoAction::Observe { index }
                }
            }
            EchoClass::Contradicted {
                confirmed_in_chunk_utf16,
            } => self.finish(
                TypingEvidence::Contradicted,
                self.confirmed_units + base + confirmed_in_chunk_utf16,
            ),
            EchoClass::Unavailable => self.finish(
                TypingEvidence::Unavailable,
                self.confirmed_units + base + last_observed,
            ),
        }
    }

    pub(crate) fn operation_deadline_report(&self) -> TypingReport {
        let in_flight = match &self.state {
            EchoState::Retyping {
                base_confirmed_in_chunk_utf16,
                ..
            } => *base_confirmed_in_chunk_utf16,
            EchoState::Awaiting {
                base_confirmed_in_chunk_utf16,
                last_observed_in_chunk_utf16,
                ..
            } => base_confirmed_in_chunk_utf16 + last_observed_in_chunk_utf16,
            _ => 0,
        };
        self.report(
            TypingEvidence::Dropped {
                requested_units: self.requested_units,
            },
            self.confirmed_units + in_flight,
        )
    }

    fn record_observed(&mut self, units: usize) {
        if let EchoState::Awaiting {
            last_observed_in_chunk_utf16,
            ..
        } = &mut self.state
        {
            *last_observed_in_chunk_utf16 = (*last_observed_in_chunk_utf16).max(units);
        }
    }

    fn advance_anchor(&mut self, anchor: String, selection_known: bool) {
        self.baseline.prefix = anchor;
        self.baseline.original = format!("{}{}", self.baseline.prefix, self.baseline.suffix);
        self.baseline.collapsed = selection_known;
        self.baseline.selection_known = selection_known;
    }

    fn send_next(&mut self, index: usize) -> EchoAction<'_> {
        let next = index + 1;
        if next < self.chunks.len() {
            self.state = EchoState::Delivering { index: next };
            return EchoAction::Send {
                index: next,
                text: &self.chunks[next].text,
                attempt: ChunkAttempt::Initial,
            };
        }
        self.finish(TypingEvidence::Confirmed, self.confirmed_units)
    }

    fn finish(&mut self, evidence: TypingEvidence, confirmed_units: usize) -> EchoAction<'_> {
        self.state = EchoState::Finished;
        EchoAction::Finish(self.report(evidence, confirmed_units))
    }

    fn report(&self, evidence: TypingEvidence, confirmed_units: usize) -> TypingReport {
        TypingReport {
            chunks: self.sent_chunks,
            confirmed_units,
            p50_echo_ms: self.p50_echo_ms(),
            evidence,
        }
    }

    fn p50_echo_ms(&self) -> Option<u64> {
        if self.echo_latencies_ms.is_empty() {
            return None;
        }
        let mut values = self.echo_latencies_ms.clone();
        values.sort_unstable();
        let middle = values.len() / 2;
        if values.len() % 2 == 1 {
            Some(values[middle])
        } else {
            Some(values[middle - 1].saturating_add(values[middle]) / 2)
        }
    }
}

#[cfg(test)]
#[path = "echo_typing_tests.rs"]
mod tests;
