use std::time::Duration;

use agent_desktop_core::{
    AdapterError, Deadline, DeliverySemantics, ErrorCode, SessionAvailability,
};

use super::*;

const SESSIONS: [SessionAvailability; 3] = [
    SessionAvailability::Unlocked,
    SessionAvailability::ScreenLocked,
    SessionAvailability::NoConsoleSession,
];
const PROBES: [AutomationProbe; 5] = [
    AutomationProbe::TargetNotRunning,
    AutomationProbe::ConsentNeeded,
    AutomationProbe::Denied,
    AutomationProbe::Granted,
    AutomationProbe::Unrecognized,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PromptResult {
    Answered,
    TimedOut,
}

struct Fake {
    session: SessionAvailability,
    before_launch: AutomationProbe,
    after_launch: AutomationProbe,
    prompt_result: PromptResult,
    launched: bool,
    launches: u32,
    prompts: u32,
    prompted_while_not_running: bool,
    prompt_budget: Option<Duration>,
}

impl Fake {
    fn new(
        session: SessionAvailability,
        before_launch: AutomationProbe,
        after_launch: AutomationProbe,
        prompt_result: PromptResult,
    ) -> Self {
        Self {
            session,
            before_launch,
            after_launch,
            prompt_result,
            launched: false,
            launches: 0,
            prompts: 0,
            prompted_while_not_running: false,
            prompt_budget: None,
        }
    }

    fn current(&self) -> AutomationProbe {
        if self.launched {
            self.after_launch
        } else {
            self.before_launch
        }
    }
}

impl AutomationEnvironment for Fake {
    fn session(&mut self) -> SessionAvailability {
        self.session
    }

    fn probe(&mut self) -> AutomationProbe {
        self.current()
    }

    fn launch_target(&mut self, _deadline: Deadline) -> Result<(), AdapterError> {
        self.launched = true;
        self.launches += 1;
        Ok(())
    }

    fn prompt(&mut self, deadline: Deadline) -> Result<(), AdapterError> {
        self.prompts += 1;
        self.prompted_while_not_running |= self.current() == AutomationProbe::TargetNotRunning;
        self.prompt_budget = Some(deadline.remaining());
        match self.prompt_result {
            PromptResult::Answered => Ok(()),
            PromptResult::TimedOut => Err(AdapterError::timeout("helper did not answer")),
        }
    }
}

fn kind(error: &AdapterError) -> Option<String> {
    error
        .details
        .as_ref()
        .and_then(|details| details["kind"].as_str())
        .map(str::to_owned)
}

#[test]
fn every_state_combination_holds_the_session_prompt_and_launch_properties() {
    let mut cases = 0;
    for session in SESSIONS {
        for before in PROBES {
            for after in PROBES {
                for prompt_result in [PromptResult::Answered, PromptResult::TimedOut] {
                    cases += 1;
                    let mut fake = Fake::new(session, before, after, prompt_result);
                    let outcome = request(&mut fake, Deadline::after(60_000).unwrap());
                    let label = format!("{session:?} {before:?} {after:?} {prompt_result:?}");

                    assert!(!fake.prompted_while_not_running, "{label}");
                    assert!(fake.launches <= 1, "{label}");
                    assert!(fake.prompts <= 1, "{label}");
                    if let Some(budget) = fake.prompt_budget {
                        assert!(budget <= PROMPT_BUDGET, "{label}");
                    }
                    if !session.is_available() {
                        let error = outcome.unwrap_err();
                        assert_eq!((fake.launches, fake.prompts), (0, 0), "{label}");
                        assert_ne!(error.code, ErrorCode::AppUnresponsive, "{label}");
                        assert_eq!(kind(&error).as_deref(), Some(session.as_str()), "{label}");
                        continue;
                    }
                    if matches!(
                        before,
                        AutomationProbe::Granted
                            | AutomationProbe::Denied
                            | AutomationProbe::Unrecognized
                    ) {
                        assert!(outcome.is_ok(), "{label}");
                        assert_eq!((fake.launches, fake.prompts), (0, 0), "{label}");
                    }
                    if before == AutomationProbe::TargetNotRunning
                        && after == AutomationProbe::TargetNotRunning
                    {
                        let error = outcome.unwrap_err();
                        assert_eq!(fake.launches, 1, "{label}");
                        assert_eq!(fake.prompts, 0, "{label}");
                        assert_eq!(
                            kind(&error).as_deref(),
                            Some("automation_target_unavailable"),
                            "{label}"
                        );
                        continue;
                    }
                    if fake.current() == AutomationProbe::ConsentNeeded {
                        assert_eq!(fake.prompts, 1, "{label}");
                        assert_eq!(
                            fake.launches,
                            u32::from(before == AutomationProbe::TargetNotRunning)
                        );
                        match prompt_result {
                            PromptResult::Answered => assert!(outcome.is_ok(), "{label}"),
                            PromptResult::TimedOut => {
                                let error = outcome.unwrap_err();
                                assert_eq!(error.code, ErrorCode::PermDenied, "{label}");
                                assert_eq!(
                                    kind(&error).as_deref(),
                                    Some("automation_permission_pending"),
                                    "{label}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(cases, 3 * 5 * 5 * 2);
}

#[test]
fn the_decision_table_never_launches_twice_and_never_prompts_a_missing_target() {
    for session in SESSIONS {
        for probe in PROBES {
            for launched in [false, true] {
                let step = next_step(session, probe, launched);
                let label = format!("{session:?} {probe:?} {launched}");
                if !session.is_available() {
                    assert_eq!(step, AutomationStep::Refuse(session), "{label}");
                }
                if probe == AutomationProbe::TargetNotRunning {
                    assert_ne!(step, AutomationStep::Prompt, "{label}");
                }
                if launched {
                    assert_ne!(step, AutomationStep::LaunchTarget, "{label}");
                }
                if step == AutomationStep::LaunchTarget {
                    assert_eq!(
                        (session, probe, launched),
                        (
                            SessionAvailability::Unlocked,
                            AutomationProbe::TargetNotRunning,
                            false
                        )
                    );
                }
            }
        }
    }
}

#[test]
fn a_prompt_timeout_after_the_outer_deadline_stays_a_timeout() {
    let expired = Deadline::after(0).unwrap();
    let error = prompt_error(AdapterError::timeout("expired"), expired);
    assert_eq!(error.code, ErrorCode::Timeout);
}

#[test]
fn a_prompt_failure_that_is_not_a_timeout_keeps_its_own_error() {
    let error = prompt_error(
        AdapterError::new(ErrorCode::AppUnresponsive, "helper rejected"),
        Deadline::after(60_000).unwrap(),
    );
    assert_eq!(error.code, ErrorCode::AppUnresponsive);
}

struct FailingLaunch(AdapterError);

impl AutomationEnvironment for FailingLaunch {
    fn session(&mut self) -> SessionAvailability {
        SessionAvailability::Unlocked
    }

    fn probe(&mut self) -> AutomationProbe {
        AutomationProbe::TargetNotRunning
    }

    fn launch_target(&mut self, _deadline: Deadline) -> Result<(), AdapterError> {
        Err(self.0.clone())
    }

    fn prompt(&mut self, _deadline: Deadline) -> Result<(), AdapterError> {
        Err(AdapterError::internal("no prompt may be shown"))
    }
}

#[test]
fn a_launch_that_fails_or_times_out_is_the_target_unavailable_not_its_own_error() {
    for error in [
        AdapterError::new(
            ErrorCode::AppNotFound,
            "NSWorkspace failed to launch the requested application",
        ),
        AdapterError::timeout("launch completion did not arrive"),
        AdapterError::new(ErrorCode::ActionFailed, "NSWorkspace could not launch"),
    ] {
        let original = format!("{}: {}", error.code.as_str(), error.message);
        let mut environment = FailingLaunch(error);
        let outcome = request(&mut environment, Deadline::after(60_000).unwrap()).unwrap_err();
        assert_eq!(outcome.code, ErrorCode::AppUnresponsive);
        assert_eq!(
            kind(&outcome).as_deref(),
            Some("automation_target_unavailable")
        );
        assert_eq!(outcome.platform_detail.as_deref(), Some(original.as_str()));
    }
}

#[test]
fn a_target_that_never_starts_reports_nothing_delivered() {
    assert_eq!(
        target_unavailable().disposition,
        DeliverySemantics::not_delivered()
    );
    let launch = launch_error(AdapterError::timeout("launch completion did not arrive"));
    assert_eq!(launch.disposition, DeliverySemantics::not_delivered());
}

struct SlowLaunch;

impl AutomationEnvironment for SlowLaunch {
    fn session(&mut self) -> SessionAvailability {
        SessionAvailability::Unlocked
    }

    fn probe(&mut self) -> AutomationProbe {
        AutomationProbe::TargetNotRunning
    }

    fn launch_target(&mut self, _deadline: Deadline) -> Result<(), AdapterError> {
        std::thread::sleep(Duration::from_millis(80));
        Ok(())
    }

    fn prompt(&mut self, _deadline: Deadline) -> Result<(), AdapterError> {
        Err(AdapterError::internal("no prompt may be shown"))
    }
}

#[test]
fn a_request_with_no_time_left_before_the_launch_stays_a_timeout() {
    let mut fake = Fake::new(
        SessionAvailability::Unlocked,
        AutomationProbe::TargetNotRunning,
        AutomationProbe::ConsentNeeded,
        PromptResult::Answered,
    );
    let error = request(&mut fake, Deadline::after(0).unwrap()).unwrap_err();
    assert_eq!(error.code, ErrorCode::Timeout);
    assert_eq!(fake.launches, 0);
}

#[test]
fn a_launch_that_uses_the_whole_budget_and_never_starts_the_target_is_target_unavailable_not_a_timeout()
 {
    let error = request(&mut SlowLaunch, Deadline::after(50).unwrap()).unwrap_err();
    assert_eq!(error.code, ErrorCode::AppUnresponsive);
    assert_eq!(
        kind(&error).as_deref(),
        Some("automation_target_unavailable")
    );
}
