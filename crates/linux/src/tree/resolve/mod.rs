use agent_desktop_core::refs::ref_identity::element_token;
use agent_desktop_core::refs::resolve_errors::{element_token_required, element_token_stale};
use agent_desktop_core::{AdapterError, Deadline, ErrorCode, LocatorEvidence, RefEntry};

use super::AtspiElement;
use super::element::ancestry::decode;
use super::resolve::resolve_errors::{
    descendant_owner_gone, is_incomplete, settle_gone, stopped_aware,
};
use super::resolve::token_resolve::resolve_token;
use super::walk::level::Level;

/// What a resolution reads. The bus implements it; a test substitutes an
/// in-memory tree and counts the reads.
pub(crate) trait Source {
    /// The guid of the accessibility bus instance the reads go to.
    fn bus_guid(&mut self) -> Result<String, AdapterError>;
    /// The ref's window frame once its process, start time and bus owner are
    /// proved the stored ones and the frame answers.
    fn verify_window(&mut self, entry: &RefEntry) -> Result<AtspiElement, AdapterError>;
    /// Whether the frame is a shell surface container, which its application
    /// root does not list directly.
    fn is_shell_frame(&mut self, frame: &AtspiElement) -> bool;
    /// The verified root of the ref's surface, carrying its window ancestry.
    fn open_window(&mut self, entry: &RefEntry) -> Result<AtspiElement, AdapterError>;
    /// The children of one node, in the order a walk records them. `toward`
    /// is the index of the child a stored path needs next; a node with too
    /// many children to list gives only that child.
    fn level(
        &mut self,
        element: &AtspiElement,
        toward: Option<usize>,
    ) -> Result<Level<AtspiElement>, AdapterError>;
    /// The evidence of one node, read as the snapshot walk reads it.
    fn evidence(&mut self, element: &AtspiElement) -> Result<LocatorEvidence, AdapterError>;
    /// Whether one `Accessible.GetRole` on the element fails in the
    /// object-gone family. An answer, a timeout or any other failure is
    /// `false`: only a gone-family error corroborates a death.
    fn role_shows_gone(&mut self, element: &AtspiElement) -> bool;
    /// Whether the element reads as a destroyed object its bridge still
    /// keeps: an empty name and an empty state set. A failed read is `false`.
    fn reads_as_destroyed(&mut self, element: &AtspiElement) -> bool;
    /// The listed name of the application when `/proc` shows it stopped.
    fn stopped_app(&mut self, pid: u32) -> Option<String>;
}

pub(super) fn settle_read_error<S: Source>(
    source: &mut S,
    entry: &RefEntry,
    element: &AtspiElement,
    error: AdapterError,
) -> AdapterError {
    if error.code != ErrorCode::AppNotFound
        || element
            .frame()
            .is_none_or(|frame| frame.bus_name() == element.bus_name())
    {
        return error;
    }
    match source.open_window(entry) {
        Ok(_) => descendant_owner_gone(element, error),
        Err(error) => error,
    }
}

/// Resolves a stored ref to the live element it was taken from, or refuses.
/// The ref's element token is read back along its recorded chain; nothing is
/// ever searched for, so a ref without a token is refused. An application
/// that left, a destroyed object and a timeout are told apart at this
/// boundary, and a timeout on a stopped process is `APP_UNRESPONSIVE`.
pub(crate) fn resolve<S: Source>(
    source: &mut S,
    entry: &RefEntry,
    deadline: Deadline,
) -> Result<AtspiElement, AdapterError> {
    if let Some(name) = source.stopped_app(entry.process.pid.get()) {
        return Err(AdapterError::app_unresponsive(&name));
    }
    let Some(raw) = element_token(entry) else {
        return Err(element_token_required(entry));
    };
    let Some(token) = decode(raw) else {
        return Err(element_token_stale(entry, "token_format", None));
    };
    let outcome = resolve_token(source, entry, &token, deadline);
    settle_outcome(source, entry, outcome)
}

/// Maps the end of one attempt to the answer the caller gets: an application
/// that left and a destroyed object are settled refusals, and a timeout on a
/// stopped process is `APP_UNRESPONSIVE`.
pub(super) fn settle_outcome<S: Source>(
    source: &mut S,
    entry: &RefEntry,
    outcome: Result<AtspiElement, AdapterError>,
) -> Result<AtspiElement, AdapterError> {
    outcome.map_err(|error| {
        let error = settle_gone(error, entry.process.pid.get());
        if error.code == ErrorCode::Timeout || is_incomplete(&error) {
            let stopped = source.stopped_app(entry.process.pid.get());
            stopped_aware(error, stopped.as_deref())
        } else {
            error
        }
    })
}

pub(super) mod landing;
pub(super) mod path_descent;
pub(super) mod resolve_anchor;
pub(crate) mod resolve_errors;
#[cfg(test)]
pub(super) mod resolve_fake;
pub(super) mod resolve_gate;
pub(super) mod resolve_source;
pub(super) mod token_resolve;
