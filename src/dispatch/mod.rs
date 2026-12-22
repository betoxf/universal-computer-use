mod app_window;
mod clipboard;
mod cursor_overlay;
mod disposition;
mod interaction;
mod keyboard_mouse;
mod notifications;
mod observation;
mod overlay_skipped;
mod parse;
pub(crate) mod sandbox;
mod session;
mod system;
mod trace;

#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
mod cursor_overlay_lifecycle_tests;

#[cfg(test)]
mod disposition_tests;

#[cfg(test)]
mod explain_failure_tests;

#[cfg(test)]
mod wait_contract_stub;

#[cfg(test)]
mod wait_contract_tests;

use agent_desktop_core::commands::mouse_hold::MouseHold;
use agent_desktop_core::{
    Action, AppError, CursorOverlayControl, PermissionReport, PlatformAdapter, WindowOp, commands,
    context::CommandContext,
};
use serde_json::Value;

use crate::cli::Commands;

pub(crate) fn dispatch(
    cmd: Commands,
    adapter: &dyn PlatformAdapter,
    permission_report: &PermissionReport,
    context: &CommandContext,
) -> Result<Value, AppError> {
    dispatch_with_batch(cmd, None, adapter, permission_report, context)
}

/// Runs one command. `batch` carries the entries the CLI already parsed, so a
/// top-level batch never reads its JSON again.
pub(crate) fn dispatch_with_batch(
    mut cmd: Commands,
    batch: Option<crate::batch::ParsedBatch>,
    adapter: &dyn PlatformAdapter,
    permission_report: &PermissionReport,
    context: &CommandContext,
) -> Result<Value, AppError> {
    let read_only = !cmd.is_mutating();
    let stdin = crate::cli_args::stdin::input(&mut cmd).is_some();
    let result = dispatch_command(cmd, batch, adapter, permission_report, context)
        .map_err(|error| settle_then_explain(adapter, error, read_only));
    crate::cli_args::stdin::redact_result(result, stdin)
}

fn settle_then_explain(
    adapter: &dyn PlatformAdapter,
    error: AppError,
    read_only: bool,
) -> AppError {
    let settled = disposition::settle_unknown_delivery(error, read_only);
    let explained = explain_failure(adapter, settled);
    disposition::settle_unknown_delivery(explained, read_only)
}

fn explain_failure(adapter: &dyn PlatformAdapter, error: AppError) -> AppError {
    match error {
        AppError::Adapter(error) => AppError::Adapter(adapter.explain_failure(error)),
        other => other,
    }
}

fn dispatch_command(
    cmd: Commands,
    batch: Option<crate::batch::ParsedBatch>,
    adapter: &dyn PlatformAdapter,
    permission_report: &PermissionReport,
    context: &CommandContext,
) -> Result<Value, AppError> {
    tracing::debug!("dispatch: {}", cmd.name());
    let overlay_session =
        if cmd.is_mutating() && context.is_headed() && context.cursor_overlay().is_enabled() {
            context.session_id().map(str::to_owned)
        } else {
            None
        };
    let scope = if matches!(&cmd, Commands::Session(args)
        if matches!(&args.action, crate::cli_args::session::SessionAction::End(_)))
    {
        context.session_end_scope()?
    } else if cmd.is_mutating() {
        context.mutating_command_scope(cmd.name())?
    } else {
        context.command_scope(cmd.name())?
    };
    if let Some(session_id) = overlay_session.as_ref() {
        let _ = adapter.update_cursor_overlay(&CursorOverlayControl::hide(session_id.clone()));
    }
    let result = match cmd {
        Commands::Snapshot(args) => observation::snapshot(args, adapter, context),
        Commands::Find(args) => observation::find(args, adapter, context),
        Commands::Screenshot(args) => observation::screenshot(args, adapter),
        Commands::Get(args) => observation::get(args, adapter, context),
        Commands::Is(args) => observation::is(args, adapter, context),
        Commands::Click(args) => interaction::ref_action(args, Action::Click, adapter, context),
        Commands::DoubleClick(args) => {
            interaction::ref_action(args, Action::DoubleClick, adapter, context)
        }
        Commands::TripleClick(args) => {
            interaction::ref_action(args, Action::TripleClick, adapter, context)
        }
        Commands::RightClick(args) => {
            interaction::ref_action(args, Action::RightClick, adapter, context)
        }
        Commands::Type(args) => interaction::type_text(args, adapter, context),
        Commands::SetValue(args) => interaction::set_value(args, adapter, context),
        Commands::Clear(args) => interaction::ref_action(args, Action::Clear, adapter, context),
        Commands::Focus(args) => interaction::ref_action(args, Action::SetFocus, adapter, context),
        Commands::Select(args) => interaction::select(args, adapter, context),
        Commands::Toggle(args) => interaction::ref_action(args, Action::Toggle, adapter, context),
        Commands::Check(args) => interaction::ref_action(args, Action::Check, adapter, context),
        Commands::Uncheck(args) => interaction::ref_action(args, Action::Uncheck, adapter, context),
        Commands::Expand(args) => interaction::ref_action(args, Action::Expand, adapter, context),
        Commands::Collapse(args) => {
            interaction::ref_action(args, Action::Collapse, adapter, context)
        }
        Commands::Scroll(args) => interaction::scroll(args, adapter, context),
        Commands::ScrollTo(args) => {
            interaction::ref_action(args, Action::ScrollTo, adapter, context)
        }
        Commands::Press(args) => keyboard_mouse::press(args, adapter, context),
        Commands::KeyDown(args) => keyboard_mouse::key_down(args, adapter),
        Commands::KeyUp(args) => keyboard_mouse::key_up(args, adapter),
        Commands::Hover(args) => keyboard_mouse::hover(args, adapter, context),
        Commands::Drag(args) => keyboard_mouse::drag(args, adapter, context),
        Commands::MouseMove(args) => keyboard_mouse::mouse_move(args, adapter, context),
        Commands::MouseClick(args) => keyboard_mouse::mouse_click(args, adapter, context),
        Commands::MouseDown(args) => {
            keyboard_mouse::mouse_hold(args, MouseHold::Down, adapter, context)
        }
        Commands::MouseUp(args) => {
            keyboard_mouse::mouse_hold(args, MouseHold::Up, adapter, context)
        }
        Commands::MouseWheel(args) => keyboard_mouse::mouse_wheel(args, adapter, context),
        Commands::Launch(args) => app_window::launch(args, adapter, context),
        Commands::CloseApp(args) => app_window::close_app(args, adapter, context),
        Commands::ListWindows(args) => app_window::list_windows(args, adapter),
        Commands::ListDisplays => commands::list_displays::execute(adapter),
        Commands::ListApps(args) => app_window::list_apps(args, adapter),
        Commands::FocusWindow(args) => app_window::focus_window(args, adapter, context),
        Commands::ResizeWindow(args) => app_window::resize_window(args, adapter, context),
        Commands::MoveWindow(args) => app_window::move_window(args, adapter, context),
        Commands::Minimize(args) => {
            app_window::window_op(args, WindowOp::Minimize, adapter, context)
        }
        Commands::Maximize(args) => {
            app_window::window_op(args, WindowOp::Maximize, adapter, context)
        }
        Commands::Restore(args) => app_window::window_op(args, WindowOp::Restore, adapter, context),
        Commands::ListSurfaces(args) => app_window::list_surfaces(args, adapter),
        Commands::OpenSystemSurface(args) => {
            app_window::open_system_surface(args, adapter, context)
        }
        Commands::ListNotifications(args) => notifications::list(args, adapter, context),
        Commands::DismissNotification(args) => notifications::dismiss(args, adapter, context),
        Commands::DismissAllNotifications(args) => {
            notifications::dismiss_all(args, adapter, context)
        }
        Commands::NotificationAction(args) => notifications::action(args, adapter, context),
        Commands::ClipboardGet(args) => clipboard::get(args, adapter, context),
        Commands::ClipboardSet(args) => clipboard::set(args, adapter, context),
        Commands::ClipboardClear => {
            commands::clipboard_clear::execute(adapter, context.physical_input_policy())
        }
        Commands::Wait(args) => system::wait(args, adapter, context),
        Commands::Status => {
            commands::status::execute_with_report_with_context(adapter, permission_report, context)
        }
        Commands::Permissions(args) => system::permissions(args, adapter, permission_report),
        Commands::Version => commands::version::execute(),
        Commands::Batch(args) => match batch {
            Some(parsed) => {
                crate::batch::execute_parsed(args, parsed, adapter, permission_report, context)
            }
            None => crate::batch::execute(args, adapter, permission_report, context),
        },
        Commands::Skills(args) => system::skills(args),
        Commands::Session(args) => session::dispatch(args, adapter, context),
        Commands::CursorOverlay(args) => cursor_overlay::dispatch(args, adapter, context),
        Commands::Trace(args) => trace::dispatch(args, context),
        Commands::Sandbox(args) => sandbox::dispatch(args, adapter),
    };
    if let Some(session_id) = overlay_session {
        let _ = adapter.update_cursor_overlay(&CursorOverlayControl::show(session_id));
    }
    scope.complete(&result)?;
    result
}
