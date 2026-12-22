use std::time::Duration;

use agent_desktop_core::{
    AdapterError, Deadline, DeliverySemantics, ErrorCode, PermissionState, SessionAvailability,
    system::launch_options::LaunchOptions,
};

use super::permission_operation::PermissionOperation;

const SYSTEM_EVENTS_BUNDLE_ID: &str = "com.apple.systemevents";
const READY_POLL: Duration = Duration::from_millis(25);

const NO_ERR: i32 = 0;
const PROC_NOT_FOUND: i32 = -600;
const ERR_AE_EVENT_NOT_PERMITTED: i32 = -1743;
const ERR_AE_EVENT_WOULD_REQUIRE_USER_CONSENT: i32 = -1744;

/// What the non-prompting Automation probe of System Events answered. The
/// target not running and consent not yet asked are different facts that the
/// public state reports alike as `unknown`; the request path needs them apart,
/// because only the first needs System Events started before a prompt can show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AutomationProbe {
    TargetNotRunning,
    ConsentNeeded,
    Denied,
    Granted,
    Unrecognized,
}

impl AutomationProbe {
    pub(crate) fn from_status(status: i32) -> Self {
        match status {
            NO_ERR => Self::Granted,
            ERR_AE_EVENT_NOT_PERMITTED => Self::Denied,
            PROC_NOT_FOUND => Self::TargetNotRunning,
            ERR_AE_EVENT_WOULD_REQUIRE_USER_CONSENT => Self::ConsentNeeded,
            _ => Self::Unrecognized,
        }
    }

    pub(crate) fn report_state(self) -> PermissionState {
        match self {
            Self::Granted => PermissionState::Granted,
            Self::Denied => PermissionState::Denied {
                suggestion: super::AUTOMATION_SUGGESTION.into(),
            },
            Self::TargetNotRunning | Self::ConsentNeeded | Self::Unrecognized => {
                PermissionState::Unknown
            }
        }
    }
}

pub(crate) const PROMPT_BUDGET: Duration = Duration::from_secs(5);
pub(crate) const LAUNCH_BUDGET: Duration = Duration::from_secs(5);
/// Time kept back from a launch so the probe that reads its result still has a deadline.
pub(crate) const READ_RESERVE: Duration = Duration::from_millis(500);

/// The next move of the Automation request. `launched` records that System
/// Events was already started once, so the request never launches twice and
/// never waits on a target that refuses to start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AutomationStep {
    Refuse(SessionAvailability),
    LaunchTarget,
    Prompt,
    Report,
}

/// The whole decision table. A session that cannot show or answer a prompt
/// refuses first. A prompt is only shown while System Events runs, because
/// `AEDeterminePermissionToAutomateTarget` answers `procNotFound` for a target
/// that is not running and shows nothing.
pub(crate) fn next_step(
    session: SessionAvailability,
    probe: AutomationProbe,
    launched: bool,
) -> AutomationStep {
    if !session.is_available() {
        return AutomationStep::Refuse(session);
    }
    match (probe, launched) {
        (AutomationProbe::ConsentNeeded, _) => AutomationStep::Prompt,
        (AutomationProbe::TargetNotRunning, false) => AutomationStep::LaunchTarget,
        (AutomationProbe::TargetNotRunning, true)
        | (AutomationProbe::Denied | AutomationProbe::Granted | AutomationProbe::Unrecognized, _) => {
            AutomationStep::Report
        }
    }
}

/// What the Automation request reads and does. The real implementation talks
/// to the OS; the test implementation records the order of calls.
pub(crate) trait AutomationEnvironment {
    fn session(&mut self) -> SessionAvailability;
    fn probe(&mut self) -> AutomationProbe;
    /// Starts System Events without activating it and returns once it
    /// answers the probe, or when `deadline` ends.
    fn launch_target(&mut self, deadline: Deadline) -> Result<(), AdapterError>;
    fn prompt(&mut self, deadline: Deadline) -> Result<(), AdapterError>;
}

/// Asks for Automation consent for System Events. Every call ends in one of:
/// the session refusal, a prompt that answered or timed out within its
/// budget, a state that needs no prompt, or a target that would not start.
pub(crate) fn request(
    environment: &mut impl AutomationEnvironment,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    let mut launched = false;
    loop {
        let session = environment.session();
        let probe = environment.probe();
        match next_step(session, probe, launched) {
            AutomationStep::Refuse(state) => {
                return Err(super::session_probe::unavailable_error(state));
            }
            AutomationStep::Report => {
                return if probe == AutomationProbe::TargetNotRunning {
                    Err(target_unavailable())
                } else {
                    Ok(())
                };
            }
            AutomationStep::LaunchTarget => {
                deadline.ensure_remaining()?;
                environment
                    .launch_target(deadline.capped(LAUNCH_BUDGET).reserving(READ_RESERVE))
                    .map_err(launch_error)?;
                launched = true;
            }
            AutomationStep::Prompt => {
                deadline.ensure_remaining()?;
                return environment
                    .prompt(deadline.capped(PROMPT_BUDGET))
                    .map_err(|error| prompt_error(error, deadline));
            }
        }
    }
}

fn target_unavailable() -> AdapterError {
    AdapterError::new(
        ErrorCode::AppUnresponsive,
        "System Events did not start, so macOS cannot show the Automation prompt",
    )
    .with_details(serde_json::json!({
        "kind": "automation_target_unavailable",
        "target": "System Events",
        "prompted": false,
    }))
    .with_disposition(DeliverySemantics::not_delivered())
    .with_suggestion(
        "Start System Events (open -g -b com.apple.systemevents) and run permissions --request again.",
    )
}

fn launch_error(error: AdapterError) -> AdapterError {
    let detail = format!("{}: {}", error.code.as_str(), error.message);
    target_unavailable().with_platform_detail(detail)
}

fn prompt_error(error: AdapterError, deadline: Deadline) -> AdapterError {
    if error.code != ErrorCode::Timeout || deadline.is_expired() {
        return error;
    }
    AdapterError::new(
        ErrorCode::PermDenied,
        "The Automation permission prompt for System Events did not finish in time",
    )
    .with_suggestion(super::AUTOMATION_SUGGESTION)
    .with_details(serde_json::json!({
        "kind": "automation_permission_pending",
        "reason": "AUTOMATION_PERMISSION_PENDING",
        "target": "System Events",
        "prompt_budget_ms": PROMPT_BUDGET.as_millis() as u64,
        "prompted": true,
    }))
}

pub(crate) struct SystemAutomation;

impl AutomationEnvironment for SystemAutomation {
    fn session(&mut self) -> SessionAvailability {
        super::session_probe::read()
    }

    fn probe(&mut self) -> AutomationProbe {
        AutomationProbe::from_status(super::imp::probe_automation_permission())
    }

    fn launch_target(&mut self, deadline: Deadline) -> Result<(), AdapterError> {
        let arguments = crate::system::launch_plan::LaunchArguments::classify(&[]);
        crate::system::launch_workspace::open(
            SYSTEM_EVENTS_BUNDLE_ID,
            &LaunchOptions::default(),
            &arguments,
            None,
            deadline,
        )
        .map(|_| ())?;
        while self.probe() == AutomationProbe::TargetNotRunning && !deadline.is_expired() {
            std::thread::sleep(deadline.remaining().min(READY_POLL));
        }
        Ok(())
    }

    fn prompt(&mut self, deadline: Deadline) -> Result<(), AdapterError> {
        super::permission_helper::request(PermissionOperation::Automation, deadline).map(|_| ())
    }
}

#[cfg(test)]
#[path = "automation_request_tests.rs"]
mod tests;
