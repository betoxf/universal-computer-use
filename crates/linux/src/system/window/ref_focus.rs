use agent_desktop_core::refs::resolve_saved_ref::resolve_saved_ref;
use agent_desktop_core::{
    AdapterError, Deadline, ErrorCode, PlatformAdapter, RefEntry, WindowInfo,
};

pub(crate) fn resolve_ref_focus_window(
    adapter: &dyn PlatformAdapter,
    entry: &RefEntry,
    deadline: Deadline,
) -> Result<WindowInfo, AdapterError> {
    let recorded = agent_desktop_core::saved_ref_focus_window(entry)?;
    adapter
        .resolve_window_strict(&recorded, deadline)
        .map_err(recorded_window_gone_is_stale)?;
    resolve_saved_ref(adapter, entry, deadline, None)?;
    Ok(recorded)
}

pub(crate) fn recorded_window_gone_is_stale(error: AdapterError) -> AdapterError {
    if error.code != ErrorCode::WindowNotFound {
        return error;
    }
    let mut stale = AdapterError::stale_ref_because("The window the ref was captured from is gone");
    stale.details = error.details;
    stale
}

#[cfg(test)]
#[path = "ref_focus_tests.rs"]
mod tests;
