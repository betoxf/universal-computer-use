use super::launch_observe::Spawned;
use super::launch_target::Plan;
use crate::system::display::session_capabilities::{
    SESSION_ENDPOINT_VARIABLES, running_in_sandbox_guest,
};
use crate::system::process::running_app::Running;
use crate::system::window::window_filter::is_unproven;
use agent_desktop_core::system::launch_options::LaunchOptions;
use agent_desktop_core::system::launch_result::LaunchResult;
use agent_desktop_core::{
    AdapterError, DeliverySemantics, ErrorCode, LaunchArrival, LaunchGuidance, ProcessId,
    WindowInfo,
};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::Duration;

pub(super) fn before_spawn(error: AdapterError) -> AdapterError {
    error.with_disposition(DeliverySemantics::not_delivered())
}

fn invalid(message: &str) -> AdapterError {
    before_spawn(AdapterError::new(ErrorCode::InvalidArgs, message))
}

pub(super) fn validate(options: &LaunchOptions) -> Result<(), AdapterError> {
    validate_in(options, running_in_sandbox_guest())
}

pub(super) fn validate_in(
    options: &LaunchOptions,
    sandbox_guest: bool,
) -> Result<(), AdapterError> {
    if sandbox_guest {
        if let Some(key) = SESSION_ENDPOINT_VARIABLES
            .iter()
            .find(|key| options.env.contains_key(**key))
        {
            return Err(before_spawn(
                AdapterError::new(
                    ErrorCode::InvalidArgs,
                    format!("The launch environment cannot override {key} inside a sandbox"),
                )
                .with_suggestion(
                    "The sandbox owns its display, accessibility bus, session bus and runtime directory. Remove this --env entry.",
                ),
            ));
        }
    }
    if options.args.iter().any(|arg| arg.contains('\0')) {
        return Err(invalid("A launch argument holds a NUL"));
    }
    let bad_env = options
        .env
        .iter()
        .any(|(key, value)| key.is_empty() || key.contains(['=', '\0']) || value.contains('\0'));
    if bad_env {
        return Err(invalid(
            "A launch environment entry has an invalid name or value",
        ));
    }
    if options.cwd.as_ref().is_some_and(|dir| !dir.is_dir()) {
        return Err(invalid("The launch working directory is not a directory"));
    }
    Ok(())
}

fn spawn_error(identifier: &str, error: &std::io::Error) -> AdapterError {
    let (code, message) = match error.kind() {
        std::io::ErrorKind::NotFound => (
            ErrorCode::AppNotFound,
            format!("'{identifier}' could not be started: the program was not found"),
        ),
        std::io::ErrorKind::PermissionDenied => (
            ErrorCode::ActionFailed,
            format!("'{identifier}' could not be started: the program is not executable"),
        ),
        kind => (
            ErrorCode::ActionFailed,
            format!("'{identifier}' could not be started ({kind})"),
        ),
    };
    let mut refusal = before_spawn(AdapterError::new(code, message));
    if let Some(errno) = error.raw_os_error() {
        refusal = refusal.with_platform_detail(format!("errno {errno}"));
    }
    refusal
}

pub(super) fn spawn(
    identifier: &str,
    plan: &Plan,
    options: &LaunchOptions,
) -> Result<Spawned, AdapterError> {
    let (program, arguments) = plan
        .argv
        .split_first()
        .ok_or_else(|| invalid("The launch command is empty"))?;
    let mut command = Command::new(program);
    command
        .args(arguments)
        .envs(&options.env)
        .env(crate::system::process::session_origin::LAUNCH_MARKER, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    unsafe { command.pre_exec(|| rustix::process::setsid().map(|_| ()).map_err(Into::into)) };
    let directory = options
        .cwd
        .as_ref()
        .or(plan.cwd.as_ref().filter(|dir| dir.is_dir()));
    if let Some(directory) = directory {
        command.current_dir(directory);
    }
    command
        .spawn()
        .map(|child| Spawned::new(child, identifier))
        .map_err(|error| spawn_error(identifier, &error))
}

/// What the focus request answered the launch: the window read after it, and
/// whether an activation request was really sent. A window already active
/// satisfies `--activate` without a send, and the launch must not claim a
/// dispatch it never made.
pub(super) struct FocusAnswer {
    pub(super) window: Option<WindowInfo>,
    pub(super) dispatched: bool,
}

/// The result for an owner and its window. A window is brought forward once,
/// only when asked, and a refusal is reported in the suggestion because the
/// launch itself succeeded. A successful `focus` returns the window read after
/// the request, or `None` when no such read is available, and that window
/// replaces the one read before it.
pub(super) fn conclude(
    owner: &Running,
    window: Option<WindowInfo>,
    options: &LaunchOptions,
    arrival: LaunchArrival,
    focus: impl FnOnce(&WindowInfo) -> Result<FocusAnswer, AdapterError>,
) -> LaunchResult {
    let mut notes = Vec::new();
    let mut window = window;
    let mut facts = arrival.facts();
    if arrival.reused_running_instance() && (!options.env.is_empty() || options.cwd.is_some()) {
        notes.push(
            "A running instance was used, so the environment and working directory of this launch were not applied.".to_owned(),
        );
    }
    if options.activate
        && let Some(target) = &window
    {
        match focus(target) {
            Ok(answer) => {
                facts.activation_dispatched = answer.dispatched;
                facts.postcondition_observed = true;
                window = answer.window.or(window);
            }
            Err(error) => {
                facts.activation_dispatched =
                    error.disposition != DeliverySemantics::not_delivered();
                notes.push(format!(
                    "The window could not be brought forward: {}",
                    error.message
                ));
            }
        }
    }
    LaunchResult {
        app: owner.name.clone(),
        pid: ProcessId::new(owner.pid),
        process_instance: Some(owner.instance.clone()),
        window,
        guidance: LaunchGuidance {
            suggestion: (!notes.is_empty()).then(|| notes.join(" ")),
            ..LaunchGuidance::default()
        },
        disposition: facts.disposition(),
    }
}

/// How long an attach keeps asking an application that does not answer for
/// its windows. An attach sends nothing, so waiting longer cannot change what
/// the application will say; a spawned application is different, because its
/// windows are still being created.
pub(super) const ATTACH_READ_GRACE: Duration = Duration::from_millis(2_000);

/// A window read that says nothing about the windows: the application did
/// not answer, or the display could not prove them.
pub(super) fn is_window_unreadable(error: &AdapterError) -> bool {
    is_unproven(error)
        || matches!(
            error.code,
            ErrorCode::Timeout
                | ErrorCode::AppUnresponsive
                | ErrorCode::AppNotFound
                | ErrorCode::WindowNotFound
        )
}

#[cfg(test)]
#[path = "launch_spawn_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "launch_conclude_tests.rs"]
mod launch_conclude_tests;
