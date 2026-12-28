use crate::{AdapterError, AppError, Deadline, PlatformAdapter, RefEntry, WindowInfo};

/// The window the ref was captured from, never another window of the process;
/// a process-owned ref's owner is its live process, whatever windows it opens.
/// The surface lookup resolves shell surfaces, the focused window and a recorded
/// window id; an entry with no window id falls back to the process's windows,
/// where the generation says which one it was.
pub(crate) fn recorded_window(
    adapter: &dyn PlatformAdapter,
    entry: &RefEntry,
    deadline: Deadline,
) -> Result<WindowInfo, AdapterError> {
    if entry.source.is_process_owned() {
        return crate::system::app_lookup::live_process_owner(adapter, entry, deadline)
            .map_err(AppError::into_adapter_error);
    }
    if let Some(window_id) = entry.source.source_window_id.as_deref()
        && let Some(process) = entry.process.identity()
        && let Some(window) = adapter.recorded_surface_window(
            process,
            window_id,
            entry.source.source_surface,
            deadline,
        )?
    {
        return Ok(window);
    }
    let resolved = crate::snapshot::resolve_window_for_surface(
        adapter,
        entry.source.source_app.as_deref(),
        entry.source.source_window_id.as_deref(),
        entry.source.source_surface,
        deadline,
    );
    let mut failure = None;
    match resolved.map_err(AppError::into_adapter_error) {
        Ok(window) if belongs_to_entry(&window, entry) => return Ok(window),
        Ok(_) => {}
        Err(error) if error.code == crate::ErrorCode::WindowNotFound => {}
        Err(error) => failure = Some(error),
    }
    if entry.source.source_window_id.is_some() {
        return Err(failure.unwrap_or_else(gone));
    }
    let listed = adapter.list_windows(
        &crate::adapter::WindowFilter {
            focused_only: false,
            app: entry.source.source_app.clone(),
        },
        deadline,
    )?;
    listed
        .into_iter()
        .find(|window| belongs_to_entry(window, entry))
        .ok_or_else(|| failure.unwrap_or_else(gone))
}

fn gone() -> AdapterError {
    AdapterError::stale_ref_because("The window the ref was captured from is gone")
}

/// Whether a live window is the one the entry was captured from: the owner kind,
/// pid and a recorded window id must agree, and process generations must agree
/// when both sides carry one, since some macOS window records omit it.
fn belongs_to_entry(window: &WindowInfo, entry: &RefEntry) -> bool {
    window.is_process_owner() == entry.source.is_process_owned()
        && window.pid == entry.process.pid
        && entry
            .source
            .source_window_id
            .as_deref()
            .is_none_or(|id| window.id == id)
        && window
            .process_instance
            .as_deref()
            .zip(entry.process.process_instance.as_deref())
            .is_none_or(|(live, saved)| live == saved)
}
