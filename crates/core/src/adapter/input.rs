use crate::{
    AdapterError, ClipboardContent, ClipboardFormat, Deadline, DragParams, InteractionLease,
    InteractionPolicy, MouseEvent, OperationReport,
};

/// `get_clipboard`/`set_clipboard` were removed pre-1.0 in favor of
/// `get_clipboard_content`/`set_clipboard_content`; the C ABI
/// (`ad_get_clipboard`/`ad_set_clipboard`) is unaffected.
pub trait InputOps: Send + Sync {
    /// The reason physical pointer delivery cannot happen in this session, if
    /// it cannot. Commands that would aim a cursor ask before any geometry or
    /// actionability work, so a session without pointer input answers at once
    /// instead of spending its wait budget on a gesture it can never send.
    fn physical_pointer_refusal(&self) -> Option<AdapterError> {
        None
    }

    /// Whether a headed keyboard delivery needs the target window activated
    /// first. An adapter whose keys can be delivered without activating
    /// another window (a Wayland session, where the compositor refuses client
    /// activation) answers false, so core skips a window focus the session
    /// cannot grant.
    fn keyboard_needs_window_activation(&self) -> bool {
        true
    }

    /// Whether a `press` for a named app injects its modifier key edges into the
    /// one session keyboard, and so has to take the machine-wide lease. An
    /// adapter that posts the whole chord to the named process answers false.
    fn targeted_press_shares_session_keyboard(&self) -> bool {
        false
    }

    /// Whether an action here can run beside the front guard, which takes every
    /// window but its target's for the user's. Two such actions at once would
    /// take each other's windows for the user's, so they need the machine-wide
    /// lease.
    fn guards_front(&self) -> bool {
        false
    }

    fn mouse_event(
        &self,
        _event: MouseEvent,
        _lease: &InteractionLease,
    ) -> Result<OperationReport, AdapterError> {
        Err(AdapterError::not_supported("mouse_event"))
    }

    /// Clicks at a screen point of the application `pid`, which stays behind the
    /// user's windows: the pointer does not move and nothing is activated. The
    /// click is for the window `window_id` names, also under other windows, or
    /// else for the application's frontmost window at the point.
    fn background_click(
        &self,
        _pid: i32,
        _window_id: Option<&str>,
        _event: MouseEvent,
        _lease: &InteractionLease,
    ) -> Result<OperationReport, AdapterError> {
        Err(AdapterError::not_supported("background_click"))
    }

    /// Clicks the window-relative point of the window with `window_id`, without
    /// activating the window or moving the OS pointer. The adapter reads the live
    /// window bounds, refuses a point outside the window or owned by another
    /// process, and sends nothing in those cases. A click on a control that
    /// shows a menu or opens a dialog takes the user's foreground, so the
    /// adapter refuses it unsent with `POLICY_DENIED` unless `policy` allows it.
    fn mouse_click_for_window(
        &self,
        _window_id: &str,
        _event: MouseEvent,
        _policy: InteractionPolicy,
        _lease: &InteractionLease,
    ) -> Result<OperationReport, AdapterError> {
        Err(AdapterError::not_supported("mouse_click_for_window"))
    }

    fn drag(
        &self,
        _params: DragParams,
        _lease: &InteractionLease,
    ) -> Result<OperationReport, AdapterError> {
        Err(AdapterError::not_supported("drag"))
    }

    fn clear_clipboard(&self, _lease: &InteractionLease) -> Result<OperationReport, AdapterError> {
        Err(AdapterError::not_supported("clear_clipboard"))
    }

    /// Reads the requested clipboard representation. Returns `Ok(None)`
    /// when the pasteboard has no data of the requested shape (or, for
    /// `Auto`, no data at all) — a normal, non-error outcome distinct from
    /// `Err(not_supported)`, which means this platform never implements
    /// clipboard reads.
    fn get_clipboard_content(
        &self,
        _format: ClipboardFormat,
        _deadline: Deadline,
    ) -> Result<Option<ClipboardContent>, AdapterError> {
        Err(AdapterError::not_supported("get_clipboard_content"))
    }

    fn set_clipboard_content(
        &self,
        _content: &ClipboardContent,
        _lease: &InteractionLease,
    ) -> Result<OperationReport, AdapterError> {
        Err(AdapterError::not_supported("set_clipboard_content"))
    }
}

#[cfg(test)]
#[path = "input_tests.rs"]
mod tests;
