use std::path::PathBuf;

use agent_desktop_core::DeliverySemantics;

use super::HeldJournal;
use crate::input::held_scope::{HeldInput, HeldScope};
use crate::input::keyboard::keymap_edit::KeymapEdit;
use crate::input::x11::seam_log_tests::{Logged, Recorded};
use crate::input::x11::xtest_sink::XtestSink;

const KEY: u8 = 38;
const BUTTON: u8 = 1;

pub(super) fn unit_scope() -> HeldScope {
    HeldScope::x11(":7", "unit-server")
}

fn hold(sink: &mut XtestSink, keys: &[u8], buttons: &[u8]) {
    for code in keys {
        sink.key(*code, true).expect("key down");
    }
    for code in buttons {
        sink.button(*code, true).expect("button down");
    }
    sink.round_trip().expect("flushed");
}

pub(super) fn scratch(name: &str) -> PathBuf {
    crate::system::test_support::scratch_dir::ScratchDir::new(&format!("ad-journal-{name}"))
        .into_path()
        .join("journal")
}

pub(super) fn held(keys: &[u8], buttons: &[u8]) -> HeldInput {
    HeldInput {
        keys: keys.to_vec(),
        buttons: buttons.to_vec(),
    }
}

pub(super) fn dead(_pid: u32, _instance: &str) -> bool {
    false
}

fn alive(_pid: u32, _instance: &str) -> bool {
    true
}

#[test]
fn a_dead_process_leaves_its_held_input_to_be_released_by_the_next_call() {
    let dir = scratch("dead");
    let logged = Logged::start();
    let mut sink = logged.sink();
    hold(&mut sink, &[KEY], &[BUTTON]);
    HeldJournal::at(dir.clone(), logged.scope(), 111)
        .record(&held(&[KEY], &[BUTTON]), &[])
        .expect("record");
    let next = HeldJournal::at(dir.clone(), logged.scope(), 222);

    let posted = next
        .release_stale_where(&mut sink, &dead)
        .expect("released");

    assert!(posted, "a record that held input reports its release");
    assert_eq!(
        logged.events()[2..],
        [Recorded::Button(BUTTON, false), Recorded::Key(KEY, false)]
    );
    assert!(next.stale_entries(&dead).is_empty());
}

#[test]
fn an_armed_record_a_call_died_with_before_any_down_is_forgotten_without_a_reported_release() {
    let dir = scratch("armed-empty");
    let logged = Logged::start();
    HeldJournal::at(dir.clone(), logged.scope(), 111)
        .arm()
        .expect("armed");
    let next = HeldJournal::at(dir.clone(), logged.scope(), 222);
    let mut sink = logged.sink();

    let posted = next.release_stale_where(&mut sink, &dead).expect("swept");

    assert!(!posted, "an empty record released nothing");
    assert!(
        !dir.join("111.json").exists(),
        "the empty record is forgotten"
    );
    assert!(logged.events().is_empty(), "no edge was sent");
}

#[test]
fn input_held_by_a_live_process_is_left_alone() {
    let dir = scratch("alive");
    let logged = Logged::start();
    let mut sink = logged.sink();
    hold(&mut sink, &[KEY], &[]);
    HeldJournal::at(dir.clone(), logged.scope(), 111)
        .record(&held(&[KEY], &[]), &[])
        .expect("record");

    HeldJournal::at(dir, logged.scope(), 222)
        .release_stale_where(&mut sink, &alive)
        .expect("released");

    assert_eq!(logged.events(), [Recorded::Key(KEY, true)]);
    assert!(logged.key_is_down(KEY));
}

#[test]
fn input_held_on_another_display_is_left_alone() {
    let dir = scratch("display");
    let logged = Logged::start();
    let mut sink = logged.sink();
    hold(&mut sink, &[KEY], &[]);
    HeldJournal::at(dir.clone(), HeldScope::x11(":9", "other-server"), 111)
        .record(&held(&[KEY], &[]), &[])
        .expect("record");

    HeldJournal::at(dir, logged.scope(), 222)
        .release_stale_where(&mut sink, &dead)
        .expect("released");

    assert_eq!(logged.events(), [Recorded::Key(KEY, true)]);
    assert!(logged.key_is_down(KEY));
}

#[test]
fn a_call_never_releases_its_own_entry_as_stale() {
    let dir = scratch("own");
    let journal = HeldJournal::at(dir, unit_scope(), 111);
    journal.record(&held(&[38], &[]), &[]).expect("record");

    assert!(journal.stale_entries(&dead).is_empty());
}

#[test]
fn recording_nothing_held_removes_the_entry() {
    let dir = scratch("clear");
    let journal = HeldJournal::at(dir.clone(), unit_scope(), 111);
    journal.record(&held(&[38], &[]), &[]).expect("record");
    journal.record(&held(&[], &[]), &[]).expect("record");

    assert!(
        HeldJournal::at(dir, unit_scope(), 222)
            .stale_entries(&dead)
            .is_empty()
    );
}

#[test]
fn an_unreadable_record_of_a_dead_process_refuses_the_call_once_and_is_set_aside() {
    let dir = scratch("junk");
    std::fs::create_dir_all(&dir).expect("dir");
    std::fs::write(dir.join("5.json"), "").expect("write");
    let logged = Logged::start();
    let mut sink = logged.sink();
    let next = HeldJournal::at(dir.clone(), logged.scope(), 222);

    let error = next
        .release_stale_where(&mut sink, &dead)
        .expect_err("the record cannot be read");

    assert_eq!(
        error.details.expect("details")["cause"],
        "held_input_record_unreadable"
    );
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert!(dir.join("5.unreadable").exists());
    next.release_stale_where(&mut sink, &dead)
        .expect("the next call proceeds");
}

#[test]
fn readable_records_are_released_even_when_another_record_is_unreadable() {
    let dir = scratch("mixed");
    let logged = Logged::start();
    let mut sink = logged.sink();
    hold(&mut sink, &[KEY], &[]);
    HeldJournal::at(dir.clone(), logged.scope(), 111)
        .record(&held(&[KEY], &[]), &[])
        .expect("record");
    std::fs::write(dir.join("5.json"), "not json").expect("write");

    HeldJournal::at(dir, logged.scope(), 222)
        .release_stale_where(&mut sink, &dead)
        .expect_err("one record cannot be read");

    assert!(logged.events().contains(&Recorded::Key(KEY, false)));
    assert!(!logged.key_is_down(KEY));
}

#[test]
fn a_record_of_a_live_process_is_never_called_unreadable() {
    let dir = scratch("livejunk");
    std::fs::create_dir_all(&dir).expect("dir");
    std::fs::write(dir.join("5.json"), "not json").expect("write");
    let logged = Logged::start();
    let mut sink = logged.sink();

    HeldJournal::at(dir, logged.scope(), 222)
        .release_stale_where(&mut sink, &alive)
        .expect("a live writer may be mid-write");
}

#[test]
fn a_remap_a_dead_process_left_pending_is_restored_by_the_next_call() {
    let dir = scratch("remap");
    let logged = Logged::start();
    let mut sink = logged.sink();
    let original = KeymapEdit {
        keycode: 12,
        keysyms: logged.keysyms_of(12),
    };
    sink.edit_keymap(&KeymapEdit {
        keycode: 12,
        keysyms: vec![0x1234, 0x1234],
    })
    .expect("the dead call's remap");
    HeldJournal::at(dir.clone(), logged.scope(), 111)
        .record(&HeldInput::default(), std::slice::from_ref(&original))
        .expect("record");
    let next = HeldJournal::at(dir, logged.scope(), 222);

    next.release_stale_where(&mut sink, &dead)
        .expect("released");

    assert_eq!(logged.keysyms_of(12), original.keysyms);
    assert!(next.stale_entries(&dead).is_empty());
}

const DEAD_PID: u32 = 4_000_000_000;

#[test]
fn a_sweep_releases_what_a_dead_call_held_and_leaves_an_unreadable_record_for_the_next_input() {
    let dir = scratch("sweep");
    let logged = Logged::start();
    let mut sink = logged.sink();
    hold(&mut sink, &[KEY], &[BUTTON]);
    HeldJournal::at(dir.clone(), logged.scope(), DEAD_PID)
        .record(&held(&[KEY], &[BUTTON]), &[])
        .expect("record");
    std::fs::write(dir.join("4000000001.json"), "not json").expect("write");
    let sweeper = HeldJournal::at(dir.clone(), logged.scope(), 222);
    assert!(sweeper.has_dead_record_on_endpoint());

    assert!(sweeper.release_readable_stale(&mut sink));

    assert!(logged.events().contains(&Recorded::Button(BUTTON, false)));
    assert!(logged.events().contains(&Recorded::Key(KEY, false)));
    assert!(dir.join("4000000001.json").exists());
    assert!(!sweeper.has_dead_record_on_endpoint());
}

#[test]
fn only_a_record_file_of_a_dead_call_is_a_dead_record_on_the_endpoint() {
    let dir = scratch("header");
    let logged = Logged::start();
    let dead = HeldJournal::at(dir.clone(), logged.scope(), DEAD_PID);
    dead.record(&held(&[KEY], &[]), &[]).expect("record");
    let record = dead.own_path();
    let sweeper = HeldJournal::at(dir.clone(), logged.scope(), 222);
    assert!(sweeper.has_dead_record_on_endpoint());
    for parked in ["unreadable", "tmp"] {
        std::fs::rename(&record, record.with_extension(parked)).expect("parked");
        assert!(!sweeper.has_dead_record_on_endpoint(), "{parked}");
        std::fs::rename(record.with_extension(parked), &record).expect("back");
    }
    assert!(sweeper.has_dead_record_on_endpoint());
}

#[test]
fn reused_pids_recover_input_even_when_the_pid_is_our_own() {
    for same_pid in [false, true] {
        let dir = scratch(if same_pid {
            "reused-own"
        } else {
            "reused-other"
        });
        let logged = Logged::start();
        let mut sink = logged.sink();
        let original = logged.keysyms_of(12);
        hold(&mut sink, &[KEY], &[BUTTON]);
        sink.edit_keymap(&KeymapEdit {
            keycode: 12,
            keysyms: vec![0x1234, 0x1234],
        })
        .expect("the previous process's remap");
        let pid = std::process::id();
        let mut old = HeldJournal::at(dir.clone(), logged.scope(), pid);
        old.instance = "previous-boot:1".into();
        old.record(
            &held(&[KEY], &[BUTTON]),
            &[KeymapEdit {
                keycode: 12,
                keysyms: original.clone(),
            }],
        )
        .unwrap();
        let next = HeldJournal::at(
            dir.clone(),
            logged.scope(),
            if same_pid { pid } else { 222 },
        );
        next.release_stale(&mut sink).unwrap();
        assert!(!logged.key_is_down(KEY));
        assert!(!logged.button_is_down(BUTTON));
        assert_eq!(logged.keysyms_of(12), original);
        assert!(!dir.join(format!("{pid}.json")).exists());
    }
}

#[test]
fn a_matching_process_instance_is_preserved_by_recovery() {
    let dir = scratch("live-instance");
    let logged = Logged::start();
    let mut sink = logged.sink();
    hold(&mut sink, &[KEY], &[]);
    let owner = HeldJournal::at(dir.clone(), logged.scope(), std::process::id());
    owner.record(&held(&[KEY], &[]), &[]).unwrap();
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(owner.own_path()).unwrap()).unwrap();
    assert_eq!(saved["instance"], owner.instance);
    HeldJournal::at(dir, logged.scope(), 222)
        .release_stale(&mut sink)
        .unwrap();
    assert_eq!(logged.events(), [Recorded::Key(KEY, true)]);
    assert!(logged.key_is_down(KEY));
    assert!(owner.own_path().exists());
}

#[test]
fn a_same_pid_record_without_a_process_token_is_quarantined() {
    let dir = scratch("missing-instance");
    let logged = Logged::start();
    let mut sink = logged.sink();
    hold(&mut sink, &[KEY], &[]);
    let journal = HeldJournal::at(dir.clone(), logged.scope(), std::process::id());
    journal.record(&held(&[KEY], &[]), &[]).unwrap();
    let path = journal.own_path();
    let mut saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved.as_object_mut().unwrap().remove("instance");
    std::fs::write(&path, saved.to_string()).unwrap();
    let error = journal
        .release_stale(&mut sink)
        .expect_err("unverifiable identity must refuse input");
    assert_eq!(
        error.details.unwrap()["cause"],
        "held_input_record_unreadable"
    );
    assert_eq!(logged.events(), [Recorded::Key(KEY, true)]);
    assert!(path.with_extension("unreadable").exists());
}

#[test]
fn a_record_with_a_list_that_does_not_read_is_set_aside_and_nothing_is_released() {
    let damages: [(&str, &str, serde_json::Value); 3] = [
        ("range", "keys", serde_json::json!([KEY, 300])),
        ("shape", "buttons", serde_json::json!("1")),
        ("missing", "evdev_buttons", serde_json::Value::Null),
    ];
    for (name, field, damage) in damages {
        let dir = scratch(&format!("damaged-{name}"));
        let logged = Logged::start();
        let mut sink = logged.sink();
        hold(&mut sink, &[KEY], &[]);
        let dead_call = HeldJournal::at(dir.clone(), logged.scope(), 111);
        dead_call.record(&held(&[KEY], &[]), &[]).unwrap();
        let path = dead_call.own_path();
        let mut saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        saved.as_object_mut().unwrap().remove(field);
        if !damage.is_null() {
            saved[field] = damage;
        }
        std::fs::write(&path, saved.to_string()).unwrap();

        let error = HeldJournal::at(dir, logged.scope(), 222)
            .release_stale_where(&mut sink, &dead)
            .expect_err(name);

        assert_eq!(
            error.details.unwrap()["cause"],
            "held_input_record_unreadable"
        );
        assert_eq!(logged.events(), [Recorded::Key(KEY, true)], "{name}");
        assert!(path.with_extension("unreadable").exists(), "{name}");
    }
}
