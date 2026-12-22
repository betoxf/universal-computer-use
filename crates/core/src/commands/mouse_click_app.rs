use crate::{
    AppError, Modifier, MouseButton, MouseEvent, MouseEventKind, Point, adapter::PlatformAdapter,
    commands::operation_response::operation_response,
};
use serde_json::{Value, json};

/// `mouse-click --app`: a click at a screen point of an application that stays
/// behind the user's windows.
pub struct MouseClickAppArgs {
    pub app: String,
    /// The window the click is for, also when another window lies over it.
    pub window_id: Option<String>,
    pub point: Point,
    pub button: MouseButton,
    pub count: u32,
    pub modifiers: Vec<Modifier>,
}

/// Moves nothing the user can feel, so it needs no `--headed`, and the overlay
/// stays out of it because that follows the real pointer.
pub fn execute(args: MouseClickAppArgs, adapter: &dyn PlatformAdapter) -> Result<Value, AppError> {
    crate::validate_mouse_click_count(args.count)?;
    args.point.validate()?;
    let lease = crate::commands::helpers::acquire_interaction_lease(adapter)?;
    let app = crate::system::app_lookup::resolve_app(Some(&args.app), adapter, lease.deadline())?;
    let mut target =
        json!({ "x": args.point.x, "y": args.point.y, "count": args.count, "app": app.name });
    if let Some(window_id) = &args.window_id {
        target["window_id"] = json!(window_id);
    }
    let event = MouseEvent {
        kind: MouseEventKind::Click { count: args.count },
        point: args.point,
        button: args.button,
        modifiers: args.modifiers,
    };
    let report = adapter.background_click(
        app.pid.get() as i32,
        args.window_id.as_deref(),
        event,
        &lease,
    )?;
    operation_response(&report, target)
}

#[cfg(test)]
#[path = "mouse_click_app_tests.rs"]
mod tests;
