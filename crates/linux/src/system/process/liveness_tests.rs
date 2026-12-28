use super::{Identity, Liveness, identity_of, verdict};
use crate::system::process::proc_stat::ProcStat;
use crate::system::process::proc_state::ProcState;
use crate::system::process::process_facts::instance_token;

fn stat(state: ProcState, start_time: u64) -> Option<ProcStat> {
    Some(ProcStat {
        state,
        parent: 1,
        start_time,
    })
}

#[test]
fn process_liveness_and_identity_cover_every_proc_stat_verdict() {
    let expected = instance_token(9);
    for (state, start_time, wanted) in [
        (ProcState::Sleeping, 9, Liveness::Alive),
        (ProcState::Running, 9, Liveness::Alive),
        (ProcState::Other, 9, Liveness::Alive),
        (ProcState::Stopped, 9, Liveness::Stopped),
        (ProcState::Zombie, 9, Liveness::Gone),
        (ProcState::Dead, 9, Liveness::Gone),
        (ProcState::Running, 10, Liveness::Gone),
    ] {
        assert_eq!(verdict(stat(state, start_time), &expected), wanted);
    }
    assert_eq!(verdict(None, &expected), Liveness::Gone);

    for (read, wanted) in [
        (Ok(stat(ProcState::Sleeping, 9)), Identity::Same),
        (Ok(stat(ProcState::Sleeping, 10)), Identity::Replaced),
        (Ok(None), Identity::Gone),
        (Ok(stat(ProcState::Zombie, 9)), Identity::Gone),
        (Err(()), Identity::Unreadable),
    ] {
        assert_eq!(identity_of(read, &expected), wanted);
    }
}

fn known(boot: &str, start: u64) -> String {
    crate::system::process::process_instance::ProcessInstance::from_boot(boot, start).render()
}

const BOOT_A: &str = "10e75f56-7acd-43a7-bd90-22951064ee2f";
const BOOT_B: &str = "20e75f56-7acd-43a7-bd90-22951064ee2f";

/// P16-4 measured that two unknown-boot tokens with one start time still named one process.
#[test]
fn only_a_contradiction_reads_a_process_as_replaced_or_gone() {
    let sleeping = |start_time| ProcStat {
        state: ProcState::Sleeping,
        parent: 1,
        start_time,
    };
    for (token, expected, alive, identity) in [
        (
            "unknown:9",
            "unknown:9",
            Liveness::Alive,
            Identity::Unreadable,
        ),
        (
            &known(BOOT_A, 9),
            "unknown:9",
            Liveness::Alive,
            Identity::Unreadable,
        ),
        (
            "unknown:9",
            &known(BOOT_A, 9),
            Liveness::Alive,
            Identity::Unreadable,
        ),
        (
            &known(BOOT_A, 9),
            &known(BOOT_A, 9),
            Liveness::Alive,
            Identity::Same,
        ),
        (
            "unknown:9",
            "unknown:10",
            Liveness::Gone,
            Identity::Replaced,
        ),
        (
            &known(BOOT_A, 9),
            &known(BOOT_B, 9),
            Liveness::Gone,
            Identity::Replaced,
        ),
    ] {
        assert_eq!(
            super::verdict_against(Some(sleeping(9)), token, expected),
            alive,
            "{token} {expected}"
        );
        assert_eq!(
            super::identity_against(Ok(Some(sleeping(9))), token, expected),
            identity,
            "{token} {expected}"
        );
    }
}

#[cfg(target_os = "linux")]
mod live {
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use super::super::{Liveness, liveness};
    use crate::system::process::process_facts;

    fn spawn_sleep() -> Child {
        Command::new("sleep")
            .arg("60")
            .stdin(Stdio::null())
            .spawn()
            .expect("sleep spawns")
    }

    fn token_of(pid: u32) -> String {
        process_facts::read(pid)
            .expect("the child is running")
            .instance
    }

    fn wait_for(pid: u32, token: &str, wanted: Liveness) -> Liveness {
        let started = Instant::now();
        loop {
            let seen = liveness(pid, token);
            if seen == wanted || started.elapsed() > Duration::from_secs(5) {
                return seen;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_live_process_moves_between_stopped_running_and_gone() {
        let mut child = spawn_sleep();
        let pid = child.id();
        let token = token_of(pid);
        assert_eq!(liveness(pid, &token), Liveness::Alive);
        assert_eq!(liveness(pid, "0000:1"), Liveness::Gone);
        Command::new("kill")
            .args(["-STOP", &pid.to_string()])
            .status()
            .expect("kill runs");
        assert_eq!(wait_for(pid, &token, Liveness::Stopped), Liveness::Stopped);
        Command::new("kill")
            .args(["-CONT", &pid.to_string()])
            .status()
            .expect("kill runs");
        assert_eq!(wait_for(pid, &token, Liveness::Alive), Liveness::Alive);
        Command::new("kill")
            .args(["-KILL", &pid.to_string()])
            .status()
            .expect("kill runs");
        assert_eq!(wait_for(pid, &token, Liveness::Gone), Liveness::Gone);
        assert!(
            std::path::Path::new(&format!("/proc/{pid}")).exists(),
            "the child is a zombie, not yet reaped"
        );
        let _ = child.wait();
    }
}
