use agent_desktop_core::{DeliveryDisposition, ErrorCode};

use crate::input::held_journal::HeldJournal;
use crate::input::held_scope::HeldInput;
use crate::input::keyboard::keymap_edit::KeymapEdit;
use crate::input::plan::Plan;
use crate::input::step::Step;
use crate::input::x11::seam_log_tests::{Logged, Recorded, roomy};
use crate::input::x11::wire_hooks_tests::{fail_at, fail_every_read, hold_before_first_read};
use crate::input::x11::worker_slot::WorkerSlot;

const CAPS_LOCK: u8 = 66;
const LETTER_A: u8 = 38;

fn toggle_caps_lock(logged: &Logged) {
    let mut sink = logged.sink();
    sink.key(CAPS_LOCK, true).expect("pressed");
    sink.key(CAPS_LOCK, false).expect("released");
    sink.round_trip().expect("flushed");
}

fn sent_letters(logged: &Logged) -> usize {
    logged
        .events()
        .iter()
        .filter(|event| matches!(event, Recorded::Key(LETTER_A, _)))
        .count()
}

fn keys_plan(steps: Vec<Step>) -> Plan {
    Plan {
        steps,
        release_origin: None,
        receiver: None,
    }
}

#[test]
fn text_chunks_read_fresh_state_before_every_chunk() {
    let logged = Logged::start();
    let keymap = logged.sink().keymap().expect("a keymap");
    let plans = crate::input::keyboard::text_plan::plan_text(&keymap, &"a".repeat(65)).unwrap();
    let mut chunks = 0;

    let error = logged
        .run(
            plans,
            &mut || {
                chunks += 1;
                if chunks == 3 {
                    toggle_caps_lock(&logged);
                }
                Ok(())
            },
            roomy(),
            None,
            None,
        )
        .expect_err("a lock change between chunks must stop text delivery");

    assert_eq!(sent_letters(&logged), 128);
    assert_eq!(
        error.disposition,
        agent_desktop_core::DeliverySemantics::delivered_unverified()
    );
}

#[test]
fn keyboard_state_changed_after_planning_refuses_before_the_first_key() {
    let logged = Logged::start();
    let keymap = logged.sink().keymap().expect("a keymap");
    let plans = crate::input::keyboard::text_plan::plan_text(&keymap, "a").unwrap();

    let error = logged
        .run(
            plans,
            &mut || {
                toggle_caps_lock(&logged);
                Ok(())
            },
            roomy(),
            None,
            None,
        )
        .expect_err("CapsLock changed while waiting for the target gate");

    assert_eq!(
        error.disposition,
        agent_desktop_core::DeliverySemantics::not_delivered()
    );
    assert_eq!(sent_letters(&logged), 0);
}

#[test]
fn failed_post_dispatch_queries_keep_delivery_evidence_and_refuse_replay() {
    for steps in [
        vec![
            Step::Key {
                code: 38,
                down: true,
            },
            Step::Key {
                code: 38,
                down: false,
            },
        ],
        vec![
            Step::Button {
                code: 1,
                down: true,
            },
            Step::Button {
                code: 1,
                down: false,
            },
        ],
    ] {
        let logged = Logged::start();
        let error = logged
            .run(
                vec![keys_plan(steps)],
                &mut || Ok(()),
                roomy(),
                None,
                Some(fail_every_read()),
            )
            .unwrap_err();
        assert_eq!(logged.events().len(), 2);
        assert_eq!(
            error.disposition,
            agent_desktop_core::DeliverySemantics::delivered_unverified()
        );
        let details = error
            .details
            .expect("dispatch evidence survives a failed query");
        assert_eq!(details["delivered_events"], 2);
        assert_eq!(details["physical_delivery_started"], true);
        assert_eq!(error.suggestion.as_deref(), Some(super::ABORT_SUGGESTION));
    }
}

#[test]
fn a_failed_first_dispatch_is_uncertain_and_unsafe_to_retry() {
    let logged = Logged::start();
    let plan = keys_plan(vec![Step::Key {
        code: 38,
        down: true,
    }]);
    let error = logged
        .run(vec![plan], &mut || Ok(()), roomy(), None, Some(fail_at(1)))
        .unwrap_err();
    assert_eq!(
        error.disposition,
        agent_desktop_core::DeliverySemantics::uncertain()
    );
    assert_eq!(error.details.unwrap()["physical_delivery_started"], true);
    assert_eq!(error.suggestion.as_deref(), Some(super::ABORT_SUGGESTION));

    let workspace =
        crate::system::test_support::scratch_dir::ScratchDir::new("ad-worker-blocked-journal");
    let dir = workspace.join("blocked");
    let _ = std::fs::remove_file(&dir);
    std::fs::write(&dir, "not a directory").unwrap();
    let refused = Logged::start();
    let error = refused
        .run_journaled_in(
            Some(dir.clone()),
            vec![keys_plan(vec![Step::Key {
                code: 38,
                down: true,
            }])],
            &mut || Ok(()),
            roomy(),
            None,
            None,
        )
        .unwrap_err();
    assert_eq!(
        error.disposition,
        agent_desktop_core::DeliverySemantics::not_delivered()
    );
    assert!(refused.events().is_empty());
    std::fs::remove_file(dir).unwrap();
}

#[test]
fn failed_stale_recovery_blocks_the_next_plan_and_keeps_the_record() {
    for pid in [4_000_000_000, std::process::id()] {
        let logged = Logged::start();
        let scratch = crate::system::test_support::scratch_dir::ScratchDir::new(&format!(
            "ad-stale-block-{pid}"
        ));
        let dir = scratch.path().to_path_buf();
        HeldJournal::at(dir.clone(), logged.scope(), pid)
            .record(
                &HeldInput {
                    keys: vec![38],
                    buttons: vec![],
                },
                &[],
            )
            .unwrap();
        let journal = HeldJournal::at(dir.clone(), logged.scope(), std::process::id());
        let plan = keys_plan(vec![Step::Key {
            code: 39,
            down: true,
        }]);
        let mut gated = false;
        logged
            .run_journaled_in(
                Some(dir.clone()),
                vec![plan],
                &mut || {
                    gated = true;
                    Ok(())
                },
                roomy(),
                Some(std::sync::Arc::new(WorkerSlot::default())),
                Some(fail_at(1)),
            )
            .expect_err("stale release was not acknowledged");
        assert!(!gated);
        assert!(!logged.events().contains(&Recorded::Key(39, true)));
        let pending = dir.join(format!("{pid}.json"));
        assert!(pending.exists());
        journal
            .release_stale(&mut logged.sink())
            .expect("recovery can be retried");
        assert!(!pending.exists());
    }
}

#[test]
fn a_point_outside_the_root_is_refused_before_any_event() {
    let logged = Logged::start();
    let (width, height) = logged.root_size();
    let (width, height) = (i32::from(width), i32::from(height));
    let outside = [
        (i32::MIN, 0),
        (-1, 0),
        (0, -1),
        (width, 0),
        (0, height),
        (5_000, 5_000),
    ];
    for (x, y) in outside {
        let moving = keys_plan(vec![
            Step::Key {
                code: 38,
                down: true,
            },
            Step::MoveTo { x, y },
        ]);

        let error = logged
            .run(vec![moving], &mut || Ok(()), roomy(), None, None)
            .expect_err("outside");

        assert_eq!(error.code, ErrorCode::InvalidArgs, "({x}, {y})");
        assert!(logged.events().is_empty(), "({x}, {y}) sent an event");
    }
    for (x, y) in [
        (0, 0),
        (width - 1, height - 1),
        (0, height - 1),
        (width - 1, 0),
    ] {
        let moving = keys_plan(vec![Step::MoveTo { x, y }]);

        logged
            .run(vec![moving], &mut || Ok(()), roomy(), None, None)
            .expect("inside");

        assert_eq!(
            logged.events().last(),
            Some(&Recorded::Move(x as i16, y as i16))
        );
    }
}

#[test]
fn owned_sticky_input_is_reported_without_claiming_bystander_input() {
    let logged = Logged::start();
    let click = keys_plan(vec![
        Step::Key {
            code: 38,
            down: true,
        },
        Step::Key {
            code: 38,
            down: false,
        },
        Step::Button {
            code: 1,
            down: true,
        },
        Step::Button {
            code: 1,
            down: false,
        },
    ]);
    let sticky = hold_before_first_read(logged.sink(), vec![38, 39], vec![1, 3]);

    let error = logged
        .run(vec![click], &mut || Ok(()), roomy(), None, Some(sticky))
        .expect_err("held");

    assert_eq!(
        error.disposition.delivery(),
        DeliveryDisposition::DeliveredUnverified
    );
    let details = error.details.expect("details");
    assert_eq!(details["leftover_buttons"], serde_json::json!([1]));
    assert_eq!(details["leftover_keys"], serde_json::json!([38]));
    assert!(logged.key_is_down(39) && logged.button_is_down(3));
    assert!(!logged.key_is_down(38) && !logged.button_is_down(1));
}

#[test]
fn the_worker_runs_the_planned_hold_between_the_keys_and_the_restore() {
    use std::time::Instant;
    let logged = Logged::start();
    let original = logged.keysyms_of(12);
    let typed = keys_plan(vec![
        Step::Keymap(KeymapEdit {
            keycode: 12,
            keysyms: vec![0x1234, 0x1234],
        }),
        Step::Key {
            code: 12,
            down: true,
        },
        Step::Key {
            code: 12,
            down: false,
        },
        Step::Pause(std::time::Duration::from_millis(50)),
        Step::Keymap(KeymapEdit {
            keycode: 12,
            keysyms: original.clone(),
        }),
    ]);
    let started = Instant::now();

    logged
        .run(vec![typed], &mut || Ok(()), roomy(), None, None)
        .expect("typed");

    assert!(
        started.elapsed() >= std::time::Duration::from_millis(50),
        "the remap was restored before the keys were consumed"
    );
    assert_eq!(logged.keysyms_of(12), original);
}

#[test]
fn an_unset_runtime_directory_refuses_a_headed_key_press_and_the_server_sees_nothing() {
    let logged = Logged::start();
    let error = logged
        .run_journaled_in(
            None,
            vec![keys_plan(vec![Step::Key {
                code: 38,
                down: true,
            }])],
            &mut || Ok(()),
            roomy(),
            None,
            None,
        )
        .unwrap_err();
    assert_eq!(
        error.details.as_ref().unwrap()["cause"],
        "held_input_unrecorded"
    );
    assert_eq!(
        error.details.as_ref().unwrap()["physical_delivery_started"],
        false
    );
    assert_eq!(
        error.disposition,
        agent_desktop_core::DeliverySemantics::not_delivered()
    );
    assert!(logged.events().is_empty());
}
