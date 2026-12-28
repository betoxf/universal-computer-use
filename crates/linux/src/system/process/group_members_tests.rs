use super::{group_has_running_member, runs_in_group};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

fn spawn_group(program: &str, args: &[&str]) -> (Child, i32) {
    let child = Command::new(program)
        .args(args)
        .process_group(0)
        .spawn()
        .unwrap();
    let group = i32::try_from(child.id()).unwrap();
    (child, group)
}

fn wait_without_reaping(pid: i32) {
    let started = Instant::now();
    loop {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        assert_eq!(
            unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, flags) },
            0
        );
        if unsafe { info.si_pid() } == pid {
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the child never exited"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_zombie_leader_alone_is_no_running_member_though_it_still_takes_signals() {
    let (mut child, group) = spawn_group("/bin/true", &[]);
    wait_without_reaping(group);

    assert_eq!(unsafe { libc::kill(-group, 0) }, 0);
    assert!(!group_has_running_member(group));
    child.wait().unwrap();
}

#[test]
fn a_sleeping_leader_is_a_running_member() {
    let (mut child, group) = spawn_group("/bin/sleep", &["30"]);

    assert!(group_has_running_member(group));
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn the_group_field_is_read_after_the_last_parenthesis_of_the_name() {
    let stat = b"41 (x) Z 1 77) S 1 99 99 0 -1";

    assert!(runs_in_group(stat, 99));
    assert!(!runs_in_group(stat, 77));
}
