use crate::{
    AppError, Modifier, MouseButton, MouseEvent, MouseEventKind, Point,
    adapter::PlatformAdapter,
    commands::{
        operation_response::operation_response,
        point_resolve::{require_cursor_policy, require_pointer_capability},
    },
    context::CommandContext,
};
use serde_json::{Value, json};

/// How long the front guard keeps watching after a window-relative click
/// returns: a menu the press opened can take the focus a moment later.
const WINDOW_CLICK_SETTLE: std::time::Duration = std::time::Duration::from_millis(250);

pub struct MouseClickArgs {
    pub x: f64,
    pub y: f64,
    pub button: MouseButton,
    pub count: u32,
    pub modifiers: Vec<Modifier>,
    pub window_id: Option<String>,
}

pub fn execute(
    args: MouseClickArgs,
    adapter: &dyn PlatformAdapter,
    context: &CommandContext,
) -> Result<Value, AppError> {
    if args.window_id.is_none() {
        require_cursor_policy(context, "mouse-click")?;
        require_pointer_capability(adapter)?;
    }
    crate::validate_mouse_click_count(args.count)?;
    let point = Point {
        x: args.x,
        y: args.y,
    };
    point.validate()?;
    let event = MouseEvent {
        kind: MouseEventKind::Click { count: args.count },
        point,
        button: args.button,
        modifiers: args.modifiers,
    };
    if let Some(window_id) = &args.window_id {
        let policy = context.physical_input_policy();
        let report = window_click(adapter, window_id, event, policy)?;
        return operation_response(
            &report,
            json!({ "window_id": window_id, "window_x": args.x, "window_y": args.y, "count": args.count }),
        );
    }
    let deadline = crate::Deadline::standard()?;
    crate::commands::point_resolve::require_point_on_display(adapter, &event.point, deadline)?;
    let _cursor = crate::cursor_overlay::hold_cursor(context, deadline);
    let lease = crate::commands::helpers::acquire_interaction_lease(adapter)?;
    let result = crate::cursor_overlay::dispatch_mouse_event_with_cursor(
        adapter, context, event, true, None, &lease,
    );
    operation_response(
        &result?,
        json!({ "x": args.x, "y": args.y, "count": args.count }),
    )
}

/// Runs a click inside a window under the front guard. The window is read under
/// the lease before the watch starts, and nothing is marked as dispatched, so
/// the settle runs from the click's return and a slow hit test cannot eat it.
fn window_click(
    adapter: &dyn PlatformAdapter,
    window_id: &str,
    event: MouseEvent,
    policy: crate::InteractionPolicy,
) -> Result<crate::OperationReport, AppError> {
    let deadline = crate::Deadline::standard()?;
    let lease = adapter.acquire_interaction_lease(deadline)?;
    let target = resolved_window(adapter, window_id, lease.deadline())?.unwrap_or_default();
    let (report, front, pending) = crate::system::front_guard::guarded_deferred(
        adapter,
        policy,
        &lease,
        crate::system::front_guard::FrontWatch {
            target,
            settle: WINDOW_CLICK_SETTLE,
            helper_wait: crate::system::front_guard::HelperWait::AfterAction,
        },
        |_| adapter.mouse_click_for_window(window_id, event, policy, &lease),
    )?;
    drop(lease);
    let (outcome, pending_reason) = match pending {
        Some(pending) => {
            let resolution = pending.with_deadline(deadline).run_around(adapter, || ()).1;
            (resolution.outcome, resolution.pending_reason)
        }
        None => (front, None),
    };
    let mut report = report.map_err(|mut error| {
        outcome.note_in_error(&mut error);
        if let Some(reason) = pending_reason {
            crate::FrontOutcome::note_watch_in(reason, &mut error.details);
        }
        error
    })?;
    outcome.note_in(&mut report.result.details);
    if let Some(reason) = pending_reason {
        crate::FrontOutcome::note_watch_in(reason, &mut report.result.details);
    }
    Ok(report)
}

/// The front-guard target for the window a click names. A window that is gone or
/// unreadable is refused; only an adapter with no window listing leaves the guard
/// without a target.
fn resolved_window(
    adapter: &dyn PlatformAdapter,
    window_id: &str,
    deadline: crate::Deadline,
) -> Result<Option<crate::system::front_target::FrontTarget>, crate::AdapterError> {
    match adapter.window_by_id(window_id, deadline) {
        Ok(Some(window)) => Ok(Some(crate::system::front_target::FrontTarget::of_process(
            adapter,
            window.pid.get(),
        ))),
        Ok(None) => Err(crate::AdapterError::new(
            crate::ErrorCode::WindowNotFound,
            format!("Window {window_id} is not a live window"),
        )
        .with_suggestion("Run 'list-windows' to read the window ids that are open")
        .unsent()),
        Err(error)
            if matches!(
                error.code,
                crate::ErrorCode::PlatformNotSupported | crate::ErrorCode::ActionNotSupported
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
#[path = "mouse_click_tests.rs"]
mod tests;
