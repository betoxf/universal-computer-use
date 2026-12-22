use super::*;

fn phases() -> Vec<EnumPhase> {
    let failure = EnumFailure {
        first_error: 5,
        attach_error: None,
        retry_error: None,
    };
    vec![
        EnumPhase::Own,
        EnumPhase::Attaching { first_error: 5 },
        EnumPhase::Default { first_error: 5 },
        EnumPhase::Done,
        EnumPhase::Failed(failure),
    ]
}

fn events() -> Vec<EnumEvent> {
    vec![
        EnumEvent::Swept,
        EnumEvent::SweepFailed(6),
        EnumEvent::Attached,
        EnumEvent::AttachRefused(7),
    ]
}

#[test]
fn every_phase_and_event_pair_has_the_designed_next_phase() {
    use EnumEvent::*;
    use EnumPhase::*;
    let failure = |first, attach, retry| {
        Failed(EnumFailure {
            first_error: first,
            attach_error: attach,
            retry_error: retry,
        })
    };
    let expected: Vec<(EnumPhase, EnumEvent, EnumPhase)> = vec![
        (Own, Swept, Done),
        (Own, SweepFailed(6), Attaching { first_error: 6 }),
        (Own, Attached, Own),
        (Own, AttachRefused(7), Own),
        (
            Attaching { first_error: 5 },
            Swept,
            Attaching { first_error: 5 },
        ),
        (
            Attaching { first_error: 5 },
            SweepFailed(6),
            Attaching { first_error: 5 },
        ),
        (
            Attaching { first_error: 5 },
            Attached,
            Default { first_error: 5 },
        ),
        (
            Attaching { first_error: 5 },
            AttachRefused(7),
            failure(5, Some(7), None),
        ),
        (Default { first_error: 5 }, Swept, Done),
        (
            Default { first_error: 5 },
            SweepFailed(6),
            failure(5, None, Some(6)),
        ),
        (
            Default { first_error: 5 },
            Attached,
            Default { first_error: 5 },
        ),
        (
            Default { first_error: 5 },
            AttachRefused(7),
            Default { first_error: 5 },
        ),
        (Done, Swept, Done),
        (Done, SweepFailed(6), Done),
        (Done, Attached, Done),
        (Done, AttachRefused(7), Done),
        (failure(5, None, None), Swept, failure(5, None, None)),
        (
            failure(5, None, None),
            SweepFailed(6),
            failure(5, None, None),
        ),
        (failure(5, None, None), Attached, failure(5, None, None)),
        (
            failure(5, None, None),
            AttachRefused(7),
            failure(5, None, None),
        ),
    ];
    assert_eq!(expected.len(), phases().len() * events().len());
    for (phase, event, next) in expected {
        assert_eq!(phase.advance(event), next, "{phase:?} + {event:?}");
    }
}

#[test]
fn a_failed_first_sweep_succeeds_once_the_default_desktop_attaches() {
    let sweeps = std::cell::Cell::new(0);
    let attaches = std::cell::Cell::new(0);
    let outcome = drive_enumeration(
        || {
            sweeps.set(sweeps.get() + 1);
            if sweeps.get() == 1 {
                EnumEvent::SweepFailed(5)
            } else {
                EnumEvent::Swept
            }
        },
        || {
            attaches.set(attaches.get() + 1);
            Ok(())
        },
    );

    assert_eq!(
        outcome,
        Ok(()),
        "the second sweep reads the Default desktop"
    );
    assert_eq!(sweeps.get(), 2);
    assert_eq!(attaches.get(), 1);
}

#[test]
fn a_sweep_that_fails_after_the_attach_is_an_error_carrying_both_codes() {
    let failure = drive_enumeration(|| EnumEvent::SweepFailed(6), || Ok(()))
        .expect_err("a second failed sweep is not a desktop without windows");

    assert_eq!(
        failure,
        EnumFailure {
            first_error: 6,
            attach_error: None,
            retry_error: Some(6),
        }
    );
}

#[test]
fn a_clean_sweep_never_attaches_and_a_refused_attach_is_an_error() {
    let mut attached = false;
    let clean = drive_enumeration(
        || EnumEvent::Swept,
        || {
            attached = true;
            Ok(())
        },
    );
    assert_eq!(clean, Ok(()));
    assert!(!attached, "a readable desktop is never reattached");

    let failure = drive_enumeration(|| EnumEvent::SweepFailed(5), || Err(1_400))
        .expect_err("a refused attach leaves the failure to report");

    assert_eq!(
        failure,
        EnumFailure {
            first_error: 5,
            attach_error: Some(1_400),
            retry_error: None,
        }
    );
}

#[test]
fn a_clean_first_sweep_never_attaches_and_attach_happens_only_after_a_failed_sweep() {
    let mut attached_without_failure = 0;
    for first in events() {
        for second in events() {
            for third in events() {
                let mut phase = EnumPhase::Own;
                let mut sweep_failed = false;
                for event in [first, second, third] {
                    if matches!(event, EnumEvent::SweepFailed(_)) {
                        sweep_failed = true;
                    }
                    let before = phase;
                    phase = phase.advance(event);
                    let moved_to_default = matches!(phase, EnumPhase::Default { .. })
                        && !matches!(before, EnumPhase::Default { .. });
                    if moved_to_default && !sweep_failed {
                        attached_without_failure += 1;
                    }
                }
            }
        }
    }
    assert_eq!(attached_without_failure, 0);
}

fn context(station: &str, desktop: &str) -> DesktopContext {
    DesktopContext {
        station: Some(station.to_string()),
        desktop: Some(desktop.to_string()),
        session: Some(0),
    }
}

#[test]
fn a_failure_reports_every_code_and_the_station_and_desktop() {
    let failure = EnumFailure {
        first_error: 5,
        attach_error: Some(1_400),
        retry_error: None,
    };
    let error = enumeration_failure(failure, &context("Service-0x0-3e7$", "Default"));
    let detail = error.platform_detail.expect("platform detail");
    assert!(detail.contains("Win32 error: 5"), "{detail}");
    assert!(detail.contains("station: Service-0x0-3e7$"), "{detail}");
    assert!(detail.contains("desktop: Default"), "{detail}");
    assert!(detail.contains("session: 0"), "{detail}");
    assert!(detail.contains("Win32 error 1400"), "{detail}");
    let details = error.details.expect("details");
    assert_eq!(details["first_win32_error"], 5);
    assert_eq!(details["desktop_attach_error"], 1_400);
    assert_eq!(details["window_station"], "Service-0x0-3e7$");
    assert!(error.suggestion.is_some());
}

#[cfg(target_os = "windows")]
#[test]
fn the_live_context_names_a_station_and_a_desktop() {
    let context = current_context();
    assert!(context.station.is_some_and(|name| !name.is_empty()));
    assert!(context.desktop.is_some_and(|name| !name.is_empty()));
    assert!(context.session.is_some());
}
