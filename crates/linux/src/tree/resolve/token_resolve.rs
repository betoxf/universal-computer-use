use agent_desktop_core::refs::ref_identity::element_token;
use agent_desktop_core::refs::resolve_errors::{element_token_stale, identity_unknown_error};
use agent_desktop_core::{AdapterError, Deadline, RefEntry};

use super::{Source, settle_read_error};
use crate::system::REGISTRY_ROOT_PATH;
use crate::tree::AtspiElement;
use crate::tree::element::ancestry::ElementToken;

/// Resolves a token ref by reading its recorded chain again, with no search.
///
/// The bus instance, the window's process, start time and bus owner, every
/// parent-child link from the application root (for a shell surface, from its
/// verified container) down to the element, and the element's identity
/// fingerprint must all still hold: the element read now must reproduce the
/// stored token exactly. A closed window whose
/// objects still answer fails at the application root, a recycled row fails
/// at its parent or at its name, and an identical twin is told apart by its
/// own address.
pub(crate) fn resolve_token<S: Source>(
    source: &mut S,
    entry: &RefEntry,
    token: &ElementToken,
    deadline: Deadline,
) -> Result<AtspiElement, AdapterError> {
    if source.bus_guid()? != token.guid {
        return Err(element_token_stale(entry, "bus", None));
    }
    let frame = source.verify_window(entry)?;
    if !token.is_window(&frame) {
        return Err(element_token_stale(entry, "window", None));
    }
    if !source.is_shell_frame(&frame) {
        let root = AtspiElement::new(token.bus.as_str(), REGISTRY_ROOT_PATH, token.pid);
        child_at(source, entry, &root, &frame, deadline).map_err(|error| {
            error.unwrap_or_else(|| element_token_stale(entry, "chain", Some(0)))
        })?;
    }
    let mut current = frame;
    for (depth, path) in token.paths.iter().enumerate().skip(1) {
        let next = AtspiElement::new(token.bus.as_str(), path.as_str(), token.pid);
        current = child_at(source, entry, &current, &next, deadline).map_err(|error| {
            error.unwrap_or_else(|| link_gone(source, entry, token, &next, depth))
        })?;
    }
    let evidence = source
        .evidence(&current)
        .map_err(|error| settle_read_error(source, entry, &current, error))?;
    match evidence.identifiers.element_token() {
        Some(live) if Some(live) == element_token(entry) => Ok(current),
        Some(_) => Err(element_token_stale(entry, "identity", None)),
        None => Err(identity_unknown_error(entry)),
    }
}

/// The answer for a parent that no longer lists the element at `depth` of the
/// chain. It is the dead marker, which lets core re-identify the ref by its
/// capture proof, only when the element is corroborated gone and the bus
/// instance and the window's owning process are still the stored ones. A
/// fault, a timeout, a live element or a link at the application root keeps
/// the chain break, which stays refused.
fn link_gone<S: Source>(
    source: &mut S,
    entry: &RefEntry,
    token: &ElementToken,
    next: &AtspiElement,
    depth: usize,
) -> AdapterError {
    let is_target = depth + 1 == token.paths.len();
    let corroborated = shows_gone(source, entry, next, is_target)
        && source.bus_guid().is_ok_and(|guid| guid == token.guid)
        && source
            .verify_window(entry)
            .is_ok_and(|frame| token.is_window(&frame));
    let reason = if corroborated && token.content {
        "content"
    } else if corroborated {
        "dead"
    } else {
        "chain"
    };
    element_token_stale(entry, reason, Some(depth))
}

/// Whether a link its parent no longer lists is gone. One `Accessible.GetRole`
/// that fails in the object-gone family shows any link gone. A destroyed GTK3
/// object still answers `GetRole` for about 16 s (P5-4) but reads an empty
/// name and an empty state set (P5-19), so the ref's own element, which
/// recorded actions at capture, is also gone when it reads that way. An
/// ancestor, or an element that recorded no action, is judged by `GetRole`
/// alone: P5-19 measured a destroyed button, nothing else.
fn shows_gone<S: Source>(
    source: &mut S,
    entry: &RefEntry,
    next: &AtspiElement,
    is_target: bool,
) -> bool {
    source.role_shows_gone(next)
        || (is_target
            && !entry.capabilities.available_actions.is_empty()
            && source.reads_as_destroyed(next))
}

/// The child of `parent` at `next`'s address, carrying the ancestry the walk
/// gives it. `Err(None)` is a link that no longer holds.
fn child_at<S: Source>(
    source: &mut S,
    entry: &RefEntry,
    parent: &AtspiElement,
    next: &AtspiElement,
    deadline: Deadline,
) -> Result<AtspiElement, Option<AdapterError>> {
    if deadline.is_expired() {
        return Err(Some(deadline.timeout_error()));
    }
    let level = source
        .level(parent, None)
        .map_err(|error| Some(settle_read_error(source, entry, parent, error)))?;
    if level.is_unread() {
        return Err(Some(identity_unknown_error(entry)));
    }
    level
        .children
        .into_iter()
        .find(|child| child.same_object(next))
        .ok_or(None)
}

#[cfg(test)]
#[path = "token_resolve_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "token_resolve_dead_tests.rs"]
mod dead_tests;
