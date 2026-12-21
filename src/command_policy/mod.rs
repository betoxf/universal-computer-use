use agent_desktop_core::{
    AdapterError, AppError, DeliverySemantics, ErrorCode, PermissionReport, PermissionScope,
    refs::validate_ref_id,
};

use crate::cli::Commands;

mod tool_policy;

pub(crate) use tool_policy::{CommandAccess, command_access, has_mutating_variant, needs_headed};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PermissionNeed {
    None,
    Accessibility,
    ScreenRecording,
    AccessibilityAndScreenRecording,
}

pub(crate) fn policy_for(cmd: &Commands) -> PermissionNeed {
    use PermissionNeed::{Accessibility, AccessibilityAndScreenRecording, None, ScreenRecording};
    match cmd {
        Commands::Version
        | Commands::Skills(_)
        | Commands::Session(_)
        | Commands::CursorOverlay(_)
        | Commands::Sandbox(_)
        | Commands::Trace(_) => None,
        Commands::Status | Commands::Permissions(_) => None,
        Commands::ListWindows(_) | Commands::ListDisplays | Commands::ListApps(_) => None,
        Commands::ClipboardGet(_) | Commands::ClipboardSet(_) | Commands::ClipboardClear => None,
        Commands::Batch(_) => None,

        Commands::Snapshot(_)
        | Commands::Find(_)
        | Commands::ListSurfaces(_)
        | Commands::ListNotifications(_) => Accessibility,

        Commands::Wait(args) if args.to_core().is_ok_and(|core| !core.needs_accessibility()) => {
            None
        }
        Commands::Wait(_) => Accessibility,

        Commands::Screenshot(a) if a.scope.app.is_some() || a.scope.window_id.is_some() => {
            AccessibilityAndScreenRecording
        }
        Commands::Screenshot(_) => ScreenRecording,

        Commands::Get(_) | Commands::Is(_) => Accessibility,

        Commands::Click(_)
        | Commands::DoubleClick(_)
        | Commands::TripleClick(_)
        | Commands::RightClick(_)
        | Commands::SetValue(_)
        | Commands::Clear(_)
        | Commands::Select(_)
        | Commands::Toggle(_)
        | Commands::Check(_)
        | Commands::Uncheck(_)
        | Commands::Expand(_)
        | Commands::Collapse(_)
        | Commands::Scroll(_)
        | Commands::ScrollTo(_) => Accessibility,

        Commands::Type(_) => Accessibility,
        Commands::Focus(_) => Accessibility,
        Commands::Press(_) | Commands::KeyDown(_) | Commands::KeyUp(_) => Accessibility,
        Commands::Hover(_)
        | Commands::Drag(_)
        | Commands::MouseMove(_)
        | Commands::MouseClick(_)
        | Commands::MouseDown(_)
        | Commands::MouseUp(_)
        | Commands::MouseWheel(_) => Accessibility,

        Commands::Launch(_)
        | Commands::CloseApp(_)
        | Commands::FocusWindow(_)
        | Commands::OpenSystemSurface(_)
        | Commands::ResizeWindow(_)
        | Commands::MoveWindow(_)
        | Commands::Minimize(_)
        | Commands::Maximize(_)
        | Commands::Restore(_)
        | Commands::DismissNotification(_)
        | Commands::DismissAllNotifications(_)
        | Commands::NotificationAction(_) => Accessibility,
    }
}

/// The permissions `cmd` can consume. `status` and `permissions` answer every
/// permission; a batch asks for the union of its entries.
pub(crate) fn permission_scope(cmd: &Commands) -> PermissionScope {
    match cmd {
        Commands::Status | Commands::Permissions(_) => PermissionScope::ALL,
        Commands::Batch(args) => crate::batch::parse_and_validate(&args.commands_json)
            .map_or(PermissionScope::ALL, |parsed| parsed.permission_scope()),
        other => scope_for(policy_for(other)),
    }
}

fn scope_for(need: PermissionNeed) -> PermissionScope {
    match need {
        PermissionNeed::None => PermissionScope::NONE,
        PermissionNeed::Accessibility => PermissionScope::ACCESSIBILITY,
        PermissionNeed::ScreenRecording => PermissionScope::SCREEN_RECORDING,
        PermissionNeed::AccessibilityAndScreenRecording => {
            PermissionScope::ACCESSIBILITY_AND_SCREEN_RECORDING
        }
    }
}

/// `--debug` captures a frame of the target, so it adds screen recording to
/// whatever the command itself asks for.
pub(crate) fn debug_scope(scope: PermissionScope, debug: bool) -> PermissionScope {
    match debug {
        true => scope.with_screen_recording(),
        false => scope,
    }
}

/// What admission settled for one command: the report it read, plus the batch
/// entries it parsed when the command is a batch.
#[derive(Debug)]
pub(crate) struct Admission {
    pub(crate) report: PermissionReport,
    pub(crate) batch: Option<crate::batch::ParsedBatch>,
}

/// Validates `cmd`, reads only the permissions it can consume, and refuses it
/// when one is denied. A batch is parsed once here, and the entries travel on
/// with the report so the run never reads its JSON again.
pub(crate) fn admit(
    cmd: &Commands,
    read_report: impl FnOnce(PermissionScope) -> Result<PermissionReport, AppError>,
) -> Result<Admission, AppError> {
    let batch = match cmd {
        Commands::Batch(args) => Some(crate::batch::parse_and_validate(&args.commands_json)?),
        _ => {
            validate_args(cmd)?;
            None
        }
    };
    let scope = match &batch {
        Some(parsed) => parsed.permission_scope(),
        None => permission_scope(cmd),
    };
    let report = if scope.is_empty() {
        PermissionReport::default()
    } else {
        read_report(scope)?
    };
    preflight(cmd, &report)?;
    Ok(Admission { report, batch })
}

pub(crate) fn preflight(cmd: &Commands, report: &PermissionReport) -> Result<(), AppError> {
    let permission = policy_for(cmd);
    if requires_accessibility(permission) && report.accessibility_denied() {
        let err = AdapterError::new(
            ErrorCode::PermDenied,
            "Accessibility permission not granted",
        )
        .with_suggestion(
            report
                .accessibility_suggestion()
                .unwrap_or("Grant Accessibility permission and retry"),
        )
        .with_disposition(DeliverySemantics::not_delivered());
        return Err(AppError::Adapter(err));
    }
    if requires_screen_recording(permission) && report.screen_recording_denied() {
        let err = AdapterError::new(
            ErrorCode::PermDenied,
            "Screen Recording permission not granted",
        )
        .with_suggestion(
            report
                .screen_recording_suggestion()
                .unwrap_or("Grant Screen Recording permission and retry"),
        )
        .with_disposition(DeliverySemantics::not_delivered());
        return Err(AppError::Adapter(err));
    }
    Ok(())
}

fn agent_id_missing(cmd: &Commands, multi_agent: bool, agent_id: Option<&str>) -> bool {
    multi_agent
        && agent_id.is_none()
        && cmd.is_mutating()
        && policy_for(cmd) == PermissionNeed::Accessibility
}

pub(crate) fn preflight_context(
    cmd: &Commands,
    context: &agent_desktop_core::context::CommandContext,
) -> Result<(), AppError> {
    if agent_id_missing(cmd, context.multi_agent(), context.agent_id()) {
        return Err(AppError::invalid_input_with_suggestion(
            "Multi-agent sessions require --agent-id for desktop actions",
            "Set --agent-id or AGENT_DESKTOP_AGENT_ID before running the command.",
        ));
    }
    Ok(())
}

pub(crate) fn validate_args(cmd: &Commands) -> Result<(), AppError> {
    match cmd {
        Commands::MouseClick(args) => {
            args.resolved_point()?;
        }
        Commands::Snapshot(args) => {
            if let Some(root) = &args.root {
                if args.surface != crate::cli_args::Surface::Window {
                    return Err(AppError::invalid_input(
                        "--root cannot be combined with --surface",
                    ));
                }
                validate_ref_id(root)?;
            }
        }
        Commands::Get(args) => {
            validate_ref_id(&args.ref_id)?;
        }
        Commands::Is(args) => {
            validate_ref_id(&args.ref_id)?;
        }
        Commands::Click(args)
        | Commands::DoubleClick(args)
        | Commands::TripleClick(args)
        | Commands::RightClick(args)
        | Commands::Clear(args)
        | Commands::Focus(args)
        | Commands::Toggle(args)
        | Commands::Check(args)
        | Commands::Uncheck(args)
        | Commands::Expand(args)
        | Commands::Collapse(args)
        | Commands::ScrollTo(args) => {
            validate_ref_id(&args.ref_id)?;
        }
        Commands::Type(args) => validate_ref_id(&args.ref_id)?,
        Commands::SetValue(args) => validate_ref_id(&args.ref_id)?,
        Commands::Select(args) => validate_ref_id(&args.ref_id)?,
        Commands::Scroll(args) => {
            validate_ref_id(&args.ref_id)?;
        }
        Commands::Hover(args) => {
            if let Some(ref_id) = &args.ref_id {
                validate_ref_id(ref_id)?;
            }
        }
        Commands::Drag(args) => {
            if let Some(ref_id) = &args.target.from {
                validate_ref_id(ref_id)?;
            }
            if let Some(ref_id) = &args.target.to {
                validate_ref_id(ref_id)?;
            }
        }
        Commands::Wait(args) => args.to_core()?.validate_mode()?,
        Commands::Batch(args) => crate::batch::validate_entries(&args.commands_json)?,
        Commands::DismissNotification(args)
            if args.expected_app.as_deref().is_none_or(str::is_empty)
                && args.expected_title.as_deref().is_none_or(str::is_empty) =>
        {
            return Err(AppError::invalid_input(
                "dismiss-notification requires --expected-app or --expected-title",
            ));
        }
        Commands::NotificationAction(args)
            if args.expected_app.as_deref().is_none_or(str::is_empty)
                && args.expected_title.as_deref().is_none_or(str::is_empty) =>
        {
            return Err(AppError::invalid_input(
                "notification-action requires --expected-app or --expected-title",
            ));
        }
        Commands::Find(_)
        | Commands::Screenshot(_)
        | Commands::Press(_)
        | Commands::KeyDown(_)
        | Commands::KeyUp(_)
        | Commands::MouseMove(_)
        | Commands::MouseDown(_)
        | Commands::MouseUp(_)
        | Commands::MouseWheel(_)
        | Commands::Launch(_)
        | Commands::CloseApp(_)
        | Commands::ListWindows(_)
        | Commands::ListDisplays
        | Commands::ListApps(_)
        | Commands::FocusWindow(_)
        | Commands::OpenSystemSurface(_)
        | Commands::ResizeWindow(_)
        | Commands::MoveWindow(_)
        | Commands::Minimize(_)
        | Commands::Maximize(_)
        | Commands::Restore(_)
        | Commands::ListSurfaces(_)
        | Commands::ListNotifications(_)
        | Commands::DismissNotification(_)
        | Commands::DismissAllNotifications(_)
        | Commands::NotificationAction(_)
        | Commands::ClipboardGet(_)
        | Commands::ClipboardSet(_)
        | Commands::ClipboardClear
        | Commands::Status
        | Commands::Permissions(_)
        | Commands::Version
        | Commands::Skills(_)
        | Commands::Session(_)
        | Commands::CursorOverlay(_)
        | Commands::Sandbox(_)
        | Commands::Trace(_) => {}
    }
    Ok(())
}

fn requires_accessibility(permission: PermissionNeed) -> bool {
    matches!(
        permission,
        PermissionNeed::Accessibility | PermissionNeed::AccessibilityAndScreenRecording
    )
}

fn requires_screen_recording(permission: PermissionNeed) -> bool {
    matches!(
        permission,
        PermissionNeed::ScreenRecording | PermissionNeed::AccessibilityAndScreenRecording
    )
}

#[cfg(test)]
mod tests;
