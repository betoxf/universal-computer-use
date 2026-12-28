use super::tests::{command, pid_file};
use super::{Exit, run, wait_for_exit};
use crate::system::process::bounded_capture::Capture;
use agent_desktop_core::Deadline;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

const RECORDS_ITS_LEADER_ON_TERM: &str = "( trap 'if [ -e /proc/$$/stat ]; then echo held; else echo gone; fi > \"$1.seen\"; exit 0' TERM; echo $$ > \"$1\"; while :; do sleep 0.01; done ) & while [ ! -s \"$1\" ]; do sleep 0.01; done; exit 0";

#[test]
fn a_successful_piped_run_signals_its_group_while_the_leader_is_unreaped() {
    let pid_file = pid_file("held-leader");
    let seen = PathBuf::from(format!("{}.seen", pid_file.display()));
    let _ = std::fs::remove_file(&seen);

    let output = run(&command(
        RECORDS_ITS_LEADER_ON_TERM,
        &pid_file,
        Duration::from_secs(10),
    ))
    .unwrap();

    assert_eq!(output.status, Some(0));
    assert_eq!(std::fs::read_to_string(&seen).unwrap().trim(), "held");
}

#[test]
fn a_child_reaped_by_another_waiter_is_reported_as_reaped_elsewhere() {
    let mut child = Command::new("/bin/sh")
        .args(["-c", "exit 0"])
        .spawn()
        .unwrap();
    child.wait().unwrap();

    let exit = wait_for_exit(
        &child,
        &Capture::Pipes {
            stdout: None,
            stderr: None,
        },
        Deadline::from_duration(Duration::from_secs(5)).unwrap(),
    );

    assert_eq!(exit.unwrap(), Exit::ReapedElsewhere);
}
