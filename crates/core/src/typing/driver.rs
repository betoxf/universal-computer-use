//! Runs echo typing against a transport, polling fast fields immediately and
//! backing off to the per-chunk deadline.

use std::time::{Duration, Instant};

use super::echo_observation::{Baseline, FieldObservation};
use super::echo_typing::{EchoAction, EchoTyping, TypingEvidence, TypingReport};
use crate::{AdapterError, Deadline};

/// What echo typing needs from the platform.
pub trait EchoTransport {
    fn send(&mut self, text: &str) -> Result<(), AdapterError>;
    fn observe(&mut self) -> FieldObservation;
}

/// Types `text`, reading the field after every chunk until it settles, the
/// operation deadline ends, or the field becomes unreadable.
pub fn execute(
    text: &str,
    deadline: Deadline,
    transport: &mut impl EchoTransport,
) -> Result<TypingReport, AdapterError> {
    execute_with_clock(text, deadline, transport, &mut RealClock::new())
}

trait Clock {
    fn now_ms(&self) -> u64;
    fn sleep_ms(&mut self, ms: u64);
}

struct RealClock {
    started: Instant,
}

impl RealClock {
    fn new() -> Self {
        Self {
            started: Instant::now(),
        }
    }
}

impl Clock for RealClock {
    fn now_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn sleep_ms(&mut self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

const PER_CHUNK_DEADLINE_MS: u64 = 400;
const FIRST_POLL_MS: u64 = 2;
const MAX_POLL_MS: u64 = 15;

fn execute_with_clock(
    text: &str,
    deadline: Deadline,
    transport: &mut impl EchoTransport,
    clock: &mut impl Clock,
) -> Result<TypingReport, AdapterError> {
    let operation_deadline_ms = clock.now_ms().saturating_add(deadline.remaining_ms());
    let Some(baseline) = Baseline::capture(&transport.observe()) else {
        return Ok(TypingReport {
            chunks: 0,
            confirmed_units: 0,
            p50_echo_ms: None,
            evidence: TypingEvidence::Unavailable,
        });
    };
    let mut typing = EchoTyping::new(text, baseline);
    let mut action = typing.begin();
    let mut chunk_deadline_ms = operation_deadline_ms;
    let mut poll_ms = FIRST_POLL_MS;
    loop {
        action = match action {
            EchoAction::Send { text, .. } => {
                if clock.now_ms() >= operation_deadline_ms {
                    if !typing.has_sent() {
                        return Err(deadline
                            .timeout_error()
                            .with_disposition(crate::DeliverySemantics::not_delivered()));
                    }
                    return Ok(typing.operation_deadline_report());
                }
                if let Err(error) = transport.send(text) {
                    return Err(
                        if typing.has_sent()
                            && matches!(
                                error.disposition,
                                crate::DeliverySemantics::NotDelivered
                                    | crate::DeliverySemantics::Unknown
                            )
                        {
                            error.with_disposition(crate::DeliverySemantics::delivered_unverified())
                        } else {
                            error
                        },
                    );
                }
                let sent_at = clock.now_ms();
                chunk_deadline_ms =
                    operation_deadline_ms.min(sent_at.saturating_add(PER_CHUNK_DEADLINE_MS));
                poll_ms = FIRST_POLL_MS;
                typing.on_sent(sent_at)
            }
            EchoAction::Observe { .. } => {
                if clock.now_ms() >= operation_deadline_ms {
                    return Ok(typing.operation_deadline_report());
                }
                let observation = transport.observe();
                let now = clock.now_ms();
                if matches!(observation, FieldObservation::Failed) && now >= operation_deadline_ms {
                    return Ok(typing.operation_deadline_report());
                }
                let final_read = now >= chunk_deadline_ms;
                match typing.on_observed(&observation, now, final_read) {
                    EchoAction::Observe { index } if !final_read => {
                        let remaining = chunk_deadline_ms.saturating_sub(now).max(1);
                        clock.sleep_ms(poll_ms.min(remaining));
                        poll_ms = poll_ms.saturating_mul(2).min(MAX_POLL_MS);
                        EchoAction::Observe { index }
                    }
                    EchoAction::Observe { .. } => return Ok(typing.operation_deadline_report()),
                    other => other,
                }
            }
            EchoAction::Finish(report) => return Ok(report),
        };
    }
}

#[cfg(test)]
#[path = "driver_tests.rs"]
mod tests;
