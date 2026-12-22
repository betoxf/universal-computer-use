use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, ErrorCode};

use super::HeldJournal;
use super::tests::{held, scratch};
use crate::input::deliver::Delivery;
use crate::input::held_scope::HeldScope;
use crate::input::held_sweep::reported;
use crate::input::held_sweep::tests::run_alone;
use crate::input::plan::Plan;
use crate::input::step::Step;
use crate::input::wayland::sink::{Edge, Emitted, SinkNeed, WaylandSink};
use crate::input::x11::seam_log_tests::Logged;

const DEAD_PID: u32 = 4_000_000_000;
const KEY: u8 = 38;
const KEYSYMS: [u32; 2] = [0x61, 0x62];
const MODULE: &str = "input::held_journal::release_tests::";

fn deadline() -> Deadline {
    Deadline::after(15_000).expect("a deadline")
}

/// The journal directory made read-only until the guard drops, so a record in
/// it cannot be removed.
struct Sealed(PathBuf);

impl Sealed {
    fn seal(dir: &Path) -> Self {
        set_mode(dir, 0o500);
        let sealed = Self(dir.to_path_buf());
        assert!(
            std::fs::write(dir.join("probe"), "").is_err(),
            "root ignores directory modes, so this test needs a normal user"
        );
        sealed
    }
}

impl Drop for Sealed {
    fn drop(&mut self) {
        set_mode(&self.0, 0o700);
    }
}

fn set_mode(dir: &Path, mode: u32) {
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).expect("a mode");
}

fn detail<'a>(error: &'a AdapterError, key: &str) -> &'a serde_json::Value {
    &error.details.as_ref().expect("details")[key]
}

/// A compositor session that answers the first `answered` batches and fails
/// every later one.
struct Answering {
    answered: usize,
}

impl WaylandSink for Answering {
    fn open(&mut self, _: &SinkNeed, _: Deadline) -> Result<HeldScope, AdapterError> {
        Err(AdapterError::internal("not opened in this test"))
    }

    fn emit(&mut self, _: &[Edge], _: Deadline) -> Result<Emitted, AdapterError> {
        if self.answered == 0 {
            return Err(AdapterError::new(ErrorCode::ActionFailed, "lost"));
        }
        self.answered -= 1;
        Ok(Emitted::Sent)
    }

    fn finish(&mut self, _: bool, _: Deadline) -> Result<(), AdapterError> {
        Ok(())
    }
}

fn session_scope() -> HeldScope {
    HeldScope {
        transport: "mutter-remote-desktop".to_owned(),
        endpoint: "guid:1.5".to_owned(),
        peer: "compositor".to_owned(),
        seat: "session".to_owned(),
    }
}

fn sweep_wayland(dir: &Path, sink: &mut Answering) -> Result<Delivery, AdapterError> {
    reported(
        HeldJournal::at(dir.to_path_buf(), session_scope(), 222)
            .release_stale_edges(sink, deadline())
            .map(|posted| Delivery {
                delivered_events: 0,
                emergency_release_posted: posted,
            }),
    )
}

#[test]
fn an_x11_release_whose_record_cannot_be_removed_is_reported_with_the_removal_failure() {
    let name = "an_x11_release_whose_record_cannot_be_removed_is_reported_with_the_removal_failure";
    run_alone(&format!("{MODULE}{name}"), || {
        let dir = scratch("unremovable-x11");
        let logged = Logged::start();
        let mut holder = logged.sink();
        holder.key(KEY, true).expect("key down");
        holder.round_trip().expect("flushed");
        HeldJournal::at(dir.clone(), logged.scope(), DEAD_PID)
            .record(&held(&[KEY], &[]), &[])
            .expect("a record of a dead call");
        let tap = Plan {
            steps: [true, false]
                .map(|down| Step::Key { code: 39, down })
                .to_vec(),
            release_origin: None,
            receiver: None,
        };

        let outcome = {
            let _sealed = Sealed::seal(&dir);
            logged.run_journaled_in(
                Some(dir.clone()),
                vec![tap],
                &mut || Ok(()),
                deadline(),
                None,
                None,
            )
        };

        let error = outcome.expect_err("the record cannot be removed");
        assert_eq!(detail(&error, "cause"), "held_input_record_not_removed");
        assert_eq!(detail(&error, "emergency_release_posted"), true);
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
        assert!(!logged.key_is_down(KEY), "the release went out");
        assert!(dir.join(format!("{DEAD_PID}.json")).exists());
    });
}

#[test]
fn a_wayland_release_whose_record_cannot_be_removed_is_reported_with_the_removal_failure() {
    let name =
        "a_wayland_release_whose_record_cannot_be_removed_is_reported_with_the_removal_failure";
    run_alone(&format!("{MODULE}{name}"), || {
        let dir = scratch("unremovable-wayland");
        HeldJournal::at(dir.clone(), session_scope(), DEAD_PID)
            .record_edges(&KEYSYMS, &[])
            .expect("a record of a dead call");

        let outcome = {
            let _sealed = Sealed::seal(&dir);
            sweep_wayland(&dir, &mut Answering { answered: 2 })
        };

        let error = outcome.expect_err("the record cannot be removed");
        assert_eq!(detail(&error, "cause"), "held_input_record_not_removed");
        assert_eq!(detail(&error, "emergency_release_posted"), true);
        assert!(dir.join(format!("{DEAD_PID}.json")).exists());
    });
}

#[test]
fn a_wayland_release_that_stops_after_one_answered_batch_reports_that_batch() {
    let name = "a_wayland_release_that_stops_after_one_answered_batch_reports_that_batch";
    run_alone(&format!("{MODULE}{name}"), || {
        let dir = scratch("half-released");
        HeldJournal::at(dir.clone(), session_scope(), DEAD_PID)
            .record_edges(&KEYSYMS, &[])
            .expect("a record of a dead call");

        let error = sweep_wayland(&dir, &mut Answering { answered: 1 })
            .expect_err("the second release is not answered");

        assert_eq!(detail(&error, "cause"), "held_input_recovery_failed");
        assert_eq!(detail(&error, "emergency_release_posted"), true);
        assert!(dir.join(format!("{DEAD_PID}.json")).exists());
    });
}
