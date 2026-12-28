use agent_desktop_core::{AdapterError, DeliverySemantics, ErrorCode, WindowOp};

pub(crate) const WS_CAPTION: u32 = 0x00C0_0000;
pub(crate) const WS_MAXIMIZEBOX: u32 = 0x0001_0000;
pub(crate) const WS_MINIMIZEBOX: u32 = 0x0002_0000;
pub(crate) const WS_THICKFRAME: u32 = 0x0004_0000;

/// A window with a title bar and without the style bit for an operation
/// cannot do it: the title bar shows the control disabled or absent. A window
/// without a caption has no such controls and takes the operation
/// programmatically. The refusal comes before any write, so nothing was
/// delivered.
pub(crate) fn ensure_window_capability(style: u32, op: &WindowOp) -> Result<(), AdapterError> {
    let (bit, style_name, verb) = match op {
        WindowOp::Maximize => (WS_MAXIMIZEBOX, "WS_MAXIMIZEBOX", "maximized"),
        WindowOp::Minimize => (WS_MINIMIZEBOX, "WS_MINIMIZEBOX", "minimized"),
        WindowOp::Resize { .. } => (WS_THICKFRAME, "WS_THICKFRAME", "resized"),
        WindowOp::Move { .. } | WindowOp::Restore => return Ok(()),
    };
    if style & WS_CAPTION != WS_CAPTION || style & bit != 0 {
        return Ok(());
    }
    Err(AdapterError::new(
        ErrorCode::ActionNotSupported,
        format!("This window cannot be {verb}: it does not have the {style_name} style"),
    )
    .with_suggestion("Run `list-windows` and pick a window that has the control for this operation")
    .with_disposition(DeliverySemantics::not_delivered()))
}

#[cfg(target_os = "windows")]
pub(crate) fn window_style(handle: super::window_enum::WindowHandle) -> u32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GWL_STYLE, GetWindowLongW};
    unsafe { GetWindowLongW(handle, GWL_STYLE) as u32 }
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn window_style(_handle: super::window_enum::WindowHandle) -> u32 {
    u32::MAX
}

#[cfg(test)]
#[path = "window_op_capability_tests.rs"]
mod tests;
