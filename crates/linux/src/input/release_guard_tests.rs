use super::ReleaseGuard;
use crate::input::held_journal::HeldJournal;
use crate::input::keyboard::keymap_edit::KeymapEdit;
use crate::input::x11::seam_log_tests::{Logged, Recorded};
use crate::input::x11::sink_error::SinkError;
use crate::input::x11::wire_hooks_tests::fail_edges;

const KEYCODE: u8 = 12;

fn remap() -> KeymapEdit {
    KeymapEdit {
        keycode: KEYCODE,
        keysyms: vec![0x1234, 0x1234],
    }
}

fn restore(logged: &Logged) -> KeymapEdit {
    KeymapEdit {
        keycode: KEYCODE,
        keysyms: logged.keysyms_of(KEYCODE),
    }
}

fn scratch(name: &str) -> std::path::PathBuf {
    crate::system::test_support::scratch_dir::ScratchDir::new(&format!("ad-{name}"))
        .into_path()
        .join("journal")
}

#[test]
fn failed_restores_remain_recoverable_until_acknowledged() {
    let dir = scratch("restore-retry");
    let logged = Logged::start();
    let original = restore(&logged);
    let mut sink = logged.sink_with(fail_edges(&[2, 3]));
    let mut guard = ReleaseGuard::new(&mut sink);
    guard.journal_to(Some(HeldJournal::at(dir.clone(), logged.scope(), 111)));
    let observer = HeldJournal::at(dir.clone(), logged.scope(), 222);
    guard.edit_keymap(&remap()).unwrap();
    guard
        .edit_keymap(&original)
        .expect_err("planned restore fails");
    guard.finish().expect_err("cleanup restore also fails");
    assert_eq!(
        observer.stale_entries(&|_, _| false)[0].remaps,
        std::slice::from_ref(&original)
    );
    assert_ne!(logged.keysyms_of(KEYCODE), original.keysyms);
    guard.finish().expect("recovery is retried");
    assert_eq!(logged.keysyms_of(KEYCODE), original.keysyms);
    assert!(observer.stale_entries(&|_, _| false).is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn keys_are_released_in_the_reverse_order_they_were_pressed() {
    let logged = Logged::start();
    let mut sink = logged.sink();
    {
        let mut guard = ReleaseGuard::new(&mut sink);
        guard.key(37, true).expect("ctrl");
        guard.key(50, true).expect("shift");
        guard.key(38, true).expect("a");
    }

    let events = logged.events();
    assert_eq!(
        events[3..],
        [
            Recorded::Key(38, false),
            Recorded::Key(50, false),
            Recorded::Key(37, false)
        ]
    );
}

#[test]
fn a_remap_is_restored_when_the_guard_is_dropped_without_finishing() {
    let logged = Logged::start();
    let original = logged.keysyms_of(KEYCODE);
    let mut sink = logged.sink();
    {
        let mut guard = ReleaseGuard::new(&mut sink);
        guard.edit_keymap(&remap()).expect("remap");
        assert_ne!(logged.keysyms_of(KEYCODE), original);
    }

    assert_eq!(logged.keysyms_of(KEYCODE), original);
}

#[test]
fn a_restoring_edit_inside_the_plan_is_not_applied_twice() {
    let logged = Logged::start();
    let original = restore(&logged);
    let mut sink = logged.sink();
    let mut guard = ReleaseGuard::new(&mut sink);
    guard.edit_keymap(&remap()).expect("remap");
    guard.edit_keymap(&original).expect("restore");
    guard.finish().expect("finish");

    let edits = logged
        .events()
        .into_iter()
        .filter(|event| *event == Recorded::Remapped)
        .count();
    assert_eq!(edits, 2);
}

#[test]
fn a_press_is_journaled_before_it_is_sent_and_cleared_when_released() {
    let dir = scratch("guard-journal");
    let logged = Logged::start();
    let mut sink = logged.sink();
    let mut guard = ReleaseGuard::new(&mut sink);
    guard.journal_to(Some(HeldJournal::at(dir.clone(), logged.scope(), 111)));
    guard.key(38, true).expect("press");
    let observer = HeldJournal::at(dir, logged.scope(), 222);

    assert_eq!(observer.stale_entries(&|_, _| false).len(), 1);
    guard.key(38, false).expect("release");
    assert!(observer.stale_entries(&|_, _| false).is_empty());
}

#[test]
fn a_press_whose_journal_cannot_be_written_is_not_sent() {
    let dir = scratch("guard-blocked");
    std::fs::write(&dir, "a file where the directory belongs").expect("file");
    let logged = Logged::start();
    let mut sink = logged.sink();
    let mut guard = ReleaseGuard::new(&mut sink);
    guard.journal_to(Some(HeldJournal::at(dir, logged.scope(), 111)));

    let error = guard.key(38, true).expect_err("the press is refused");
    drop(guard);

    assert!(matches!(error, SinkError::Journal(_)));
    assert!(logged.events().is_empty());
}

#[test]
fn a_remap_is_journaled_with_the_original_keysyms_before_it_is_sent() {
    let dir = scratch("guard-remap");
    let logged = Logged::start();
    let original = restore(&logged);
    let mut sink = logged.sink();
    let mut guard = ReleaseGuard::new(&mut sink);
    guard.journal_to(Some(HeldJournal::at(dir.clone(), logged.scope(), 111)));
    guard.edit_keymap(&remap()).expect("remap");
    let observer = HeldJournal::at(dir, logged.scope(), 222);

    let pending = observer.stale_entries(&|_, _| false);
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].remaps, [original]);
    guard.finish().expect("finish");
    assert!(observer.stale_entries(&|_, _| false).is_empty());
}

fn aborted(guard: &mut ReleaseGuard<'_>) -> serde_json::Value {
    let stopped = agent_desktop_core::AdapterError::internal("stopped between steps");
    guard
        .abort(stopped, "inspect first")
        .details
        .expect("delivery evidence")
}

#[test]
fn an_abort_after_a_completed_tap_posts_no_emergency_release() {
    let logged = Logged::start();
    let mut sink = logged.sink();
    let mut guard = ReleaseGuard::new(&mut sink);
    guard.key(38, true).expect("press");
    guard.key(38, false).expect("release");

    let details = aborted(&mut guard);

    assert_eq!(details["delivered_events"], 2);
    assert!(details.get("emergency_release_posted").is_none());
}

#[test]
fn an_abort_with_a_key_held_reports_the_release_after_it_went_out() {
    let logged = Logged::start();
    let mut sink = logged.sink();
    let mut guard = ReleaseGuard::new(&mut sink);
    guard.key(38, true).expect("press");

    let details = aborted(&mut guard);

    assert_eq!(details["emergency_release_posted"], true);
    assert_eq!(details["emergency_release_acknowledged"], true);
    let released = |events: &[Recorded]| events.last() == Some(&Recorded::Key(38, false));
    logged.wait_for(released);
    assert!(released(&logged.events()), "the held key went up");
}
