use super::*;

#[test]
fn expired_permission_deadline_fails_without_native_calls() {
    let error = report(Deadline::after(0).unwrap()).unwrap_err();

    assert_eq!(error.code, agent_desktop_core::ErrorCode::Timeout);
}

#[test]
fn a_scoped_report_leaves_the_permissions_it_did_not_probe_unknown() {
    let report = report_for(
        PermissionScope::ACCESSIBILITY,
        Deadline::after(5_000).unwrap(),
    )
    .unwrap();

    assert_eq!(report.screen_recording, PermissionState::Unknown);
    assert_eq!(report.automation, PermissionState::Unknown);
}

#[test]
fn an_empty_scope_reads_nothing_even_with_a_spent_deadline() {
    let report = report_for(PermissionScope::NONE, Deadline::after(0).unwrap()).unwrap();

    assert_eq!(report, PermissionReport::default());
}

#[test]
fn a_scoped_report_still_honors_the_deadline() {
    let error =
        report_for(PermissionScope::ACCESSIBILITY, Deadline::after(0).unwrap()).unwrap_err();

    assert_eq!(error.code, agent_desktop_core::ErrorCode::Timeout);
}

#[test]
fn automation_probe_maps_without_a_prompting_state() {
    assert_eq!(map_automation_probe(0), PermissionState::Granted);
    assert!(matches!(
        map_automation_probe(-1743),
        PermissionState::Denied { .. }
    ));
    assert_eq!(map_automation_probe(-1744), PermissionState::Unknown);
    assert_eq!(map_automation_probe(-600), PermissionState::Unknown);
}

struct StubAutomation {
    session: agent_desktop_core::SessionAvailability,
    probe: automation_request::AutomationProbe,
    events: Vec<&'static str>,
}

impl automation_request::AutomationEnvironment for StubAutomation {
    fn session(&mut self) -> agent_desktop_core::SessionAvailability {
        self.session
    }

    fn probe(&mut self) -> automation_request::AutomationProbe {
        self.probe
    }

    fn launch_target(&mut self, _deadline: Deadline) -> Result<(), AdapterError> {
        self.events.push("launch");
        Ok(())
    }

    fn prompt(&mut self, _deadline: Deadline) -> Result<(), AdapterError> {
        self.events.push("prompt");
        Ok(())
    }
}

fn granted_report() -> PermissionReport {
    PermissionReport {
        accessibility: PermissionState::Granted,
        screen_recording: PermissionState::Granted,
        automation: PermissionState::Unknown,
    }
}

#[test]
fn post_helper_preflight_is_the_authoritative_permission_state() {
    let mut requested = Vec::new();
    let mut automation = StubAutomation {
        session: agent_desktop_core::SessionAvailability::Unlocked,
        probe: automation_request::AutomationProbe::ConsentNeeded,
        events: Vec::new(),
    };
    let report = request_report_with(
        Deadline::after(1_000).unwrap(),
        |operation, _| {
            requested.push(operation);
            Ok(false)
        },
        &mut automation,
        |_| Ok(granted_report()),
    )
    .unwrap();

    assert_eq!(requested.len(), 2);
    assert_eq!(automation.events, ["prompt"]);
    assert_eq!(report.accessibility, PermissionState::Granted);
    assert_eq!(report.automation, PermissionState::Unknown);
}

#[test]
fn a_locked_screen_refuses_the_request_before_any_prompt_is_shown() {
    for session in [
        agent_desktop_core::SessionAvailability::ScreenLocked,
        agent_desktop_core::SessionAvailability::NoConsoleSession,
    ] {
        let mut automation = StubAutomation {
            session,
            probe: automation_request::AutomationProbe::ConsentNeeded,
            events: Vec::new(),
        };
        let error = request_report_with(
            Deadline::after(1_000).unwrap(),
            |_, _| panic!("no helper may run without a usable session"),
            &mut automation,
            |_| panic!("no report may be built without a usable session"),
        )
        .unwrap_err();

        assert_ne!(error.code, agent_desktop_core::ErrorCode::AppUnresponsive);
        assert_eq!(error.details.unwrap()["kind"], session.as_str());
        assert!(automation.events.is_empty());
    }
}

#[test]
fn a_missing_system_events_is_started_before_the_prompt_is_asked_for() {
    struct Ordered(Vec<&'static str>, bool);
    impl automation_request::AutomationEnvironment for Ordered {
        fn session(&mut self) -> agent_desktop_core::SessionAvailability {
            agent_desktop_core::SessionAvailability::Unlocked
        }
        fn probe(&mut self) -> automation_request::AutomationProbe {
            if self.1 {
                automation_request::AutomationProbe::ConsentNeeded
            } else {
                automation_request::AutomationProbe::TargetNotRunning
            }
        }
        fn launch_target(&mut self, _deadline: Deadline) -> Result<(), AdapterError> {
            self.0.push("launch");
            self.1 = true;
            Ok(())
        }
        fn prompt(&mut self, _deadline: Deadline) -> Result<(), AdapterError> {
            self.0.push("prompt");
            Ok(())
        }
    }
    let mut automation = Ordered(Vec::new(), false);
    request_report_with(
        Deadline::after(1_000).unwrap(),
        |_, _| Ok(true),
        &mut automation,
        |_| Ok(granted_report()),
    )
    .unwrap();
    assert_eq!(automation.0, ["launch", "prompt"]);
}

#[test]
fn the_passive_automation_state_is_the_same_for_a_missing_target_and_an_unasked_consent() {
    assert_eq!(map_automation_probe(-600), map_automation_probe(-1744));
}
