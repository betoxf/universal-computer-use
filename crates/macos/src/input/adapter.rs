use agent_desktop_core::{
    AdapterError, ClipboardContent, ClipboardFormat, Deadline, DragParams, InputOps,
    InteractionLease, InteractionPolicy, MouseEvent, OperationReport,
};

use crate::adapter::MacOSAdapter;

impl InputOps for MacOSAdapter {
    fn guards_front(&self) -> bool {
        !crate::system::caller::KEEPS_FRONT
    }

    fn mouse_event(
        &self,
        event: MouseEvent,
        lease: &InteractionLease,
    ) -> Result<OperationReport, AdapterError> {
        let report = crate::input::pointer_report::pointer_report(&event);
        crate::input::mouse::synthesize_mouse(event, lease.deadline())?;
        Ok(report)
    }

    fn background_click(
        &self,
        pid: i32,
        window_id: Option<&str>,
        event: MouseEvent,
        lease: &InteractionLease,
    ) -> Result<OperationReport, AdapterError> {
        crate::actions::background_click::click_app(pid, window_id, event, lease.deadline())
    }

    #[cfg(target_os = "macos")]
    fn mouse_click_for_window(
        &self,
        window_id: &str,
        event: MouseEvent,
        policy: InteractionPolicy,
        lease: &InteractionLease,
    ) -> Result<OperationReport, AdapterError> {
        crate::actions::window_click::click_window(window_id, event, policy, lease.deadline())
    }

    fn drag(
        &self,
        params: DragParams,
        lease: &InteractionLease,
    ) -> Result<OperationReport, AdapterError> {
        let report = OperationReport::drag_dispatched(&params);
        crate::input::mouse::synthesize_drag(params, lease.deadline())?;
        Ok(report)
    }

    fn clear_clipboard(&self, lease: &InteractionLease) -> Result<OperationReport, AdapterError> {
        crate::input::clipboard::clear(lease.deadline())?;
        Ok(OperationReport::clipboard_written("clipboard-clear", false))
    }

    fn get_clipboard_content(
        &self,
        format: ClipboardFormat,
        deadline: Deadline,
    ) -> Result<Option<ClipboardContent>, AdapterError> {
        crate::input::clipboard::get_content(format, deadline)
    }

    fn set_clipboard_content(
        &self,
        content: &ClipboardContent,
        lease: &InteractionLease,
    ) -> Result<OperationReport, AdapterError> {
        crate::input::clipboard::set_content(content, lease.deadline())?;
        Ok(OperationReport::clipboard_written("clipboard-set", true))
    }
}
