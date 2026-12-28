use crate::{AppError, adapter::PlatformAdapter, commands::operation_response::operation_response};
use serde_json::{Value, json};

/// How long the front guard keeps watching after a headless close returns: a
/// closing application can raise a save prompt or hand the focus elsewhere.
const CLOSE_SETTLE: std::time::Duration = std::time::Duration::from_millis(500);

pub struct CloseAppArgs {
    pub app: String,
    pub window_id: Option<String>,
    pub force: bool,
    pub policy: crate::InteractionPolicy,
}

pub fn execute(args: CloseAppArgs, adapter: &dyn PlatformAdapter) -> Result<Value, AppError> {
    if adapter.is_protected_process(&args.app) {
        return Err(protected_process_error(&args.app));
    }
    let deadline = crate::Deadline::standard()?;
    let expected = crate::commands::helpers::resolve_app_scope(
        Some(&args.app),
        args.window_id.as_deref(),
        adapter,
        deadline,
    )?;
    let protected = adapter.is_protected_process(&args.app)
        || adapter.is_protected_process(&expected.name)
        || expected
            .bundle_id
            .as_deref()
            .is_some_and(|bundle| adapter.is_protected_process(bundle));
    if protected {
        return Err(protected_process_error(&args.app));
    }
    let scope = crate::InteractionLeaseScope::for_input(
        args.policy.allow_focus_steal || adapter.guards_front(),
        expected.bundle_id.as_deref(),
        Some(expected.pid),
    );
    let lease = adapter.acquire_scoped_interaction_lease(scope, deadline)?;
    let live = crate::commands::helpers::revalidate_app_for_mutation(
        adapter,
        &expected,
        lease.deadline(),
    )?;
    let (report, front) = crate::system::front_guard::guarded(
        adapter,
        args.policy,
        &lease,
        crate::system::front_guard::FrontWatch {
            target: crate::system::front_target::FrontTarget::of_process(adapter, live.pid.get()),
            settle: CLOSE_SETTLE,
            helper_wait: crate::system::front_guard::HelperWait::Never,
        },
        |_| adapter.close_app(&live, args.force, &lease, args.policy),
    )?;
    let mut report = report.map_err(|mut error| {
        front.note_in_error(&mut error);
        error
    })?;
    front.note_in(&mut report.result.details);
    operation_response(
        &report,
        json!({
            "app": args.app,
            "method": if args.force { "force" } else { "graceful" },
        }),
    )
}

fn protected_process_error(app: &str) -> AppError {
    AppError::invalid_input_with_suggestion(
        format!("'{app}' is a protected system process and cannot be closed"),
        "Target a regular application; session-critical processes are never closed.",
    )
}

#[cfg(test)]
#[path = "close_app_tests.rs"]
mod tests;
