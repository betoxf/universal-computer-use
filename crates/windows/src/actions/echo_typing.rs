//! The Windows transport echo-paced typing drives: it re-checks keyboard focus,
//! posts one chunk, and reads the field back through a [`FieldReader`].

use agent_desktop_core::actions::TypingMode;
use agent_desktop_core::typing::{
    EchoTransport, FieldObservation, TypingDetails, TypingEvidence, TypingReport, execute,
};
use agent_desktop_core::{ActionResult, AdapterError, Deadline, ErrorCode};

use crate::actions::physical_target::{
    ensure_elevation_allows, focus_lost_before_delivery, keyboard_focus_ready,
};
use crate::input::keyboard::{planned_chunks, post_chunk, with_progress};
use crate::tree::echo_text::{EchoProbe, MAX_ECHO_FIELD_UTF16};
use crate::tree::element::UIAElement;

/// How echo typing's report reaches the result: a paced run's report decides
/// the result, and a delivery echo never saw only annotates it.
pub(crate) enum TypingAttachment {
    Paced(TypingReport),
    Unobserved(TypingReport),
    Absent,
}

impl TypingAttachment {
    pub(crate) fn apply(self, result: ActionResult) -> Result<ActionResult, AdapterError> {
        match self {
            Self::Paced(report) => report.apply(result),
            Self::Unobserved(report) => Ok(result.with_details(serde_json::json!({
                "typing": TypingDetails::from_report(&report),
            }))),
            Self::Absent => Ok(result),
        }
    }
}

/// Whether this request paces with echo reads: `--interval-ms` keeps its own
/// clock and never reads the field.
pub(crate) fn paces_with_echo(typing_mode: TypingMode) -> bool {
    match typing_mode {
        TypingMode::EchoPaced => true,
        TypingMode::FixedIntervalUnit => false,
    }
}

/// The field read echo typing paces against, so a test can script it.
pub(crate) trait FieldReader {
    fn read(&mut self, deadline: Deadline, limit: usize) -> FieldObservation;
}

impl FieldReader for EchoProbe {
    fn read(&mut self, deadline: Deadline, limit: usize) -> FieldObservation {
        self.observe(deadline, limit)
    }
}

/// Runs echo-paced typing. `None` means echo observed nothing about this
/// delivery - the field cannot answer a read, or the baseline read failed
/// before anything was sent - so the caller sends the text blind.
pub(crate) fn type_paced(
    element: &UIAElement,
    text: &str,
    deadline: Deadline,
) -> Result<Option<TypingReport>, AdapterError> {
    let Some(probe) = EchoProbe::prepare(element, deadline) else {
        return Ok(None);
    };
    let mut transport = WindowsEchoTransport::new(
        || keyboard_focus_ready(element, deadline),
        probe,
        text,
        deadline,
    )?;
    let report = execute(text, deadline, &mut transport)?;
    if observed_nothing(&report) {
        return Ok(None);
    }
    Ok(Some(report))
}

/// Whether echo never saw this delivery: a baseline read that failed before
/// anything was sent. An unreadable field mid-run reports the chunks it sent.
pub(crate) fn observed_nothing(report: &TypingReport) -> bool {
    report.chunks == 0 && matches!(report.evidence, TypingEvidence::Unavailable)
}

/// The report for a delivery echo typing did not observe, counting the batches
/// the blind send posts.
pub(crate) fn unobserved_report(text: &str) -> Result<TypingReport, AdapterError> {
    Ok(TypingReport {
        chunks: planned_chunks(text)?,
        confirmed_units: 0,
        p50_echo_ms: None,
        evidence: TypingEvidence::Unavailable,
    })
}

/// A drop with nothing confirmed is reported as the UIPI refusal behind it,
/// because a blocked `SendInput` looks exactly like a drop (A9-2).
pub(crate) fn refuse_drop_behind_uipi(
    element: &UIAElement,
    report: &TypingReport,
) -> Result<(), AdapterError> {
    if !matches!(report.evidence, TypingEvidence::Dropped { .. }) || report.confirmed_units > 0 {
        return Ok(());
    }
    match ensure_elevation_allows(element) {
        Err(denied) if denied.code == ErrorCode::PermDenied => Err(denied
            .with_details(serde_json::json!({ "typing": TypingDetails::from_report(report) }))),
        _ => Ok(()),
    }
}

pub(crate) struct WindowsEchoTransport<F, R>
where
    F: FnMut() -> Result<bool, AdapterError>,
    R: FieldReader,
{
    verify_focus: F,
    field: R,
    deadline: Deadline,
    total_chunks: usize,
    typed_utf16: usize,
    delivered_chunks: usize,
}

impl<F, R> WindowsEchoTransport<F, R>
where
    F: FnMut() -> Result<bool, AdapterError>,
    R: FieldReader,
{
    pub(crate) fn new(
        verify_focus: F,
        field: R,
        text: &str,
        deadline: Deadline,
    ) -> Result<Self, AdapterError> {
        Ok(Self {
            verify_focus,
            field,
            deadline,
            total_chunks: planned_chunks(text)?,
            typed_utf16: text.encode_utf16().count(),
            delivered_chunks: 0,
        })
    }

    /// The field bound grows by the request's own length once text is on its
    /// way, so a field that grows as it is typed keeps echoing.
    pub(crate) fn read_limit(&self) -> usize {
        if self.delivered_chunks == 0 {
            return MAX_ECHO_FIELD_UTF16;
        }
        MAX_ECHO_FIELD_UTF16.saturating_add(self.typed_utf16)
    }

    fn partial(&self, error: AdapterError, started: bool) -> AdapterError {
        with_progress(error, self.delivered_chunks, self.total_chunks, started)
    }
}

impl<F, R> EchoTransport for WindowsEchoTransport<F, R>
where
    F: FnMut() -> Result<bool, AdapterError>,
    R: FieldReader,
{
    fn send(&mut self, text: &str) -> Result<(), AdapterError> {
        match (self.verify_focus)() {
            Ok(true) => {}
            Ok(false) => return Err(self.partial(focus_lost_before_delivery(), false)),
            Err(error) => return Err(self.partial(error, false)),
        }
        if let Err(error) = self.deadline.ensure_remaining() {
            return Err(self.partial(error, false));
        }
        if let Err(error) = post_chunk(text) {
            return Err(self.partial(error, true));
        }
        self.delivered_chunks += 1;
        Ok(())
    }

    fn observe(&mut self) -> FieldObservation {
        let limit = self.read_limit();
        self.field.read(self.deadline, limit)
    }
}

#[cfg(test)]
#[path = "echo_typing_tests.rs"]
mod tests;
