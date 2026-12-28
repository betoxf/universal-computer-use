use std::sync::atomic::{AtomicU32, Ordering};

use super::*;

static NEXT_TEST_PID: AtomicU32 = AtomicU32::new(4_194_305);

/// A synthetic pid owned by one test. Dropping it removes the entry so no
/// other test can observe or race on it.
pub(crate) struct ForeignPid {
    pid: u32,
}

impl ForeignPid {
    pub(crate) fn new() -> Self {
        Self {
            pid: NEXT_TEST_PID.fetch_add(1, Ordering::Relaxed),
        }
    }

    pub(crate) fn for_pid(pid: u32) -> Self {
        Self { pid }
    }

    pub(crate) fn get(&self) -> u32 {
        self.pid
    }
}

impl Drop for ForeignPid {
    fn drop(&mut self) {
        if let Some(entries) = FOREIGN
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
        {
            entries.remove(&self.pid);
        }
    }
}

#[test]
fn a_recorded_pid_has_a_token_and_a_stranger_has_none() {
    let known = ForeignPid::new();
    let stranger = ForeignPid::new();
    record(known.get(), instance_of("guid", ":1.5"));
    assert_eq!(token(known.get()).as_deref(), Some("bus:guid::1.5"));
    assert_eq!(token(stranger.get()), None);
}

#[test]
fn only_a_token_that_carries_the_prefix_is_adopted() {
    let pid = ForeignPid::new();
    adopt(pid.get(), Some("boot:77"));
    assert_eq!(token(pid.get()), None);
    adopt(pid.get(), Some("bus:g::1.9"));
    assert_eq!(token(pid.get()).as_deref(), Some("bus:g::1.9"));
}

#[test]
fn adopted_token_is_not_overwritten() {
    let pid = ForeignPid::new();
    adopt(pid.get(), Some("bus:g1::1.42"));
    record(pid.get(), instance_of("g2", ":1.99"));
    assert_eq!(token(pid.get()).as_deref(), Some("bus:g1::1.42"));
}

#[test]
fn unique_name_is_not_overwritten() {
    let pid = ForeignPid::new();
    record(pid.get(), instance_of("g1", ":1.42"));
    record(pid.get(), instance_of("g1", "org.gnome.Shell"));
    assert_eq!(token(pid.get()).as_deref(), Some("bus:g1::1.42"));
    record(pid.get(), instance_of("g2", "org.gnome.Shell"));
    assert_eq!(token(pid.get()).as_deref(), Some("bus:g1::1.42"));
    record(pid.get(), instance_of("g3", ":1.99"));
    assert_eq!(token(pid.get()).as_deref(), Some("bus:g1::1.42"));
}

#[test]
fn same_bus_reused_pid_updates_recorded_token() {
    let pid = ForeignPid::new();
    record(pid.get(), instance_of("g1", ":1.5"));
    record(pid.get(), instance_of("g1", ":1.9"));
    assert_eq!(token(pid.get()).as_deref(), Some("bus:g1::1.9"));
}

#[test]
fn same_bus_reused_pid_updates_adopted_token() {
    let pid = ForeignPid::new();
    adopt(pid.get(), Some("bus:g1::1.5"));
    record(pid.get(), instance_of("g1", ":1.9"));
    assert_eq!(token(pid.get()).as_deref(), Some("bus:g1::1.9"));
}

#[test]
fn well_known_name_is_upgraded_to_unique_name() {
    let pid = ForeignPid::new();
    record(pid.get(), instance_of("g2", "org.gnome.Shell"));
    record(pid.get(), instance_of("g1", ":1.42"));
    assert_eq!(token(pid.get()).as_deref(), Some("bus:g1::1.42"));
}

#[test]
fn own_pid_is_never_recorded_as_foreign() {
    let pid = std::process::id();
    record(pid, instance_of("g", ":1.42"));
    adopt(pid, Some("bus:g::1.42"));
    assert_eq!(token(pid), None);
}

#[cfg(target_os = "linux")]
#[test]
fn local_instance_can_read_stat_despite_foreign_pid_collision() {
    use crate::system::process::{identity::Identity, liveness, proc_stat, process_facts};
    use crate::system::signal::{self, Sent, Signal};

    let mut child = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .expect("sleep spawns");
    let pid = child.id();
    let guard = ForeignPid::for_pid(pid);
    let instance = process_facts::read(pid).expect("child is running").instance;
    record(pid, instance_of("g", ":1.42"));
    let local_identity = liveness::identity(pid, &instance);
    let local_liveness = liveness::liveness(pid, &instance);
    let foreign_identity = liveness::identity(pid, "bus:g::1.42");
    let guarded_stat = proc_stat::read_stat(pid);
    let foreign_signal = signal::send(pid, "bus:g::1.42", Signal::Term);
    let local_signal = signal::send(pid, &instance, Signal::Term);
    drop(guard);
    let _ = child.kill();
    child.wait().expect("child can be reaped");

    assert_eq!(local_identity, Identity::Same);
    assert_eq!(local_liveness, liveness::Liveness::Alive);
    assert_eq!(foreign_identity, Identity::Unreadable);
    assert_eq!(guarded_stat, Err(()));
    assert!(foreign_signal.is_err());
    assert_eq!(
        local_signal.expect("local signal is delivered"),
        Sent::Delivered
    );
}
