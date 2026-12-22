use std::time::Duration;

use crate::input::held_scope::HeldInput;
use crate::input::x11::seam_log_tests::{Logged, Recorded, deadline};
use crate::input::x11::verify;

const RELEASE_AFTER: Duration = Duration::from_millis(60);

#[test]
fn a_transient_release_read_does_not_fail_or_reinject_the_shortcut() {
    for keys in [vec![64, 23], vec![64, 76]] {
        let logged = Logged::start();
        let mut holder = logged.sink();
        for code in &keys {
            holder.key(*code, true).expect("held by a bystander");
        }
        holder.round_trip().expect("flushed");
        let releasing = keys.clone();
        let release = std::thread::spawn(move || {
            std::thread::sleep(RELEASE_AFTER);
            for code in releasing {
                holder.key(code, false).expect("released");
            }
            holder.round_trip().expect("flushed");
        });
        let touched = HeldInput {
            keys: keys.clone(),
            buttons: Vec::new(),
        };
        let mut sink = logged.sink();

        verify::check(&mut sink, &touched, deadline(1_000)).expect("keys settled released");
        release.join().expect("the bystander released");

        let releases = logged
            .events()
            .into_iter()
            .filter(|event| matches!(event, Recorded::Key(_, false)))
            .count();
        assert_eq!(releases, keys.len(), "the shortcut was not released twice");
    }
}

#[test]
fn a_persistent_touched_key_still_fails_and_runs_release_cleanup() {
    let logged = Logged::start();
    let mut holder = logged.sink();
    holder.key(64, true).expect("held by a bystander");
    holder.round_trip().expect("flushed");
    let touched = HeldInput {
        keys: vec![64],
        buttons: Vec::new(),
    };
    let mut sink = logged.sink();

    let error = verify::check(&mut sink, &touched, deadline(1_000)).expect_err("key stays held");

    assert_eq!(
        error.details.unwrap()["leftover_keys"],
        serde_json::json!([64])
    );
    assert_eq!(
        logged.events(),
        [Recorded::Key(64, true), Recorded::Key(64, false)]
    );
    assert!(!logged.key_is_down(64));
}

#[test]
fn button_release_settles_without_reinjection_but_a_held_button_still_refuses() {
    let logged = Logged::start();
    let mut holder = logged.sink();
    holder.button(1, true).expect("held by a bystander");
    holder.round_trip().expect("flushed");
    let release = std::thread::spawn(move || {
        std::thread::sleep(RELEASE_AFTER);
        holder.button(1, false).expect("released");
        holder.round_trip().expect("flushed");
        holder
    });
    let touched = HeldInput {
        keys: Vec::new(),
        buttons: vec![1],
    };
    let mut sink = logged.sink();

    verify::check(&mut sink, &touched, deadline(1_000)).expect("button release settles");
    let mut holder = release.join().expect("the bystander released");

    assert_eq!(
        logged.events(),
        [Recorded::Button(1, true), Recorded::Button(1, false)],
        "a delayed read must not inject another release"
    );
    holder.button(1, true).expect("held again");
    holder.round_trip().expect("flushed");
    let error =
        verify::check(&mut sink, &touched, deadline(1_000)).expect_err("button remains held");
    assert_eq!(
        error.disposition,
        agent_desktop_core::DeliverySemantics::delivered_unverified()
    );
    assert_eq!(
        error.details.expect("held input evidence")["leftover_buttons"],
        serde_json::json!([1])
    );
    assert!(!logged.button_is_down(1));
}
