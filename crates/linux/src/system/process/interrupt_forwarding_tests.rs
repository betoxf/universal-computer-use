use super::super::bounded_command::run;
use super::super::bounded_command::tests::{
    IGNORES_TERM, OBEYS_TERM, PID_FILE_ENV, command, group_ends, group_has_running_member,
    pid_file, wait_for_pid,
};
use super::{ActiveGroup, BlockedSignals};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

fn helper_name(helper: &str) -> String {
    let module = module_path!();
    let local = module.split_once("::").map_or(module, |(_, rest)| rest);
    format!("{local}::{helper}")
}

static HOST_SAW_HANGUP: AtomicBool = AtomicBool::new(false);

extern "C" fn host_hangup_handler(_: i32) {
    HOST_SAW_HANGUP.store(true, Ordering::SeqCst);
}

fn installed_hangup_handler() -> usize {
    let mut current: libc::sigaction = unsafe { std::mem::zeroed() };
    unsafe { libc::sigaction(libc::SIGHUP, std::ptr::null(), &mut current) };
    current.sa_sigaction
}

#[test]
#[ignore = "re-executed as a child by a_host_handler_is_chained_and_restored_after_the_run"]
fn helper_host_with_its_own_hangup_handler() {
    let Some(pid_file) = std::env::var_os(PID_FILE_ENV) else {
        return;
    };
    let host_handler = host_hangup_handler as extern "C" fn(i32) as usize;
    unsafe { libc::signal(libc::SIGHUP, host_handler) };
    let outcome = run(&command(
        OBEYS_TERM,
        Path::new(&pid_file),
        Duration::from_secs(60),
    ));
    assert!(
        outcome.is_ok(),
        "the run lost its child: {:?}",
        outcome.err()
    );
    let started = Instant::now();
    while !HOST_SAW_HANGUP.load(Ordering::SeqCst) {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the host handler never ran"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(installed_hangup_handler(), host_handler);
}

#[test]
fn a_host_handler_is_chained_and_restored_after_the_run() {
    let pids = pid_file("chain");
    let mut host = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            &helper_name("helper_host_with_its_own_hangup_handler"),
        ])
        .env(PID_FILE_ENV, &pids)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let group = wait_for_pid(&pids);

    unsafe { libc::kill(host.id() as i32, libc::SIGHUP) };
    let status = host.wait().unwrap();

    assert!(status.success(), "the host lost its handler: {status}");
    assert!(!group_has_running_member(group));
}

#[test]
#[ignore = "re-executed as a child by two_concurrent_runs_are_both_stopped_by_one_interrupt"]
fn helper_runs_two_commands_at_once() {
    let Some(base) = std::env::var_os(PID_FILE_ENV) else {
        return;
    };
    let runs: Vec<_> = ["a", "b"]
        .into_iter()
        .map(|suffix| {
            let file = PathBuf::from(format!("{}-{suffix}", base.to_string_lossy()));
            std::thread::spawn(move || run(&command(OBEYS_TERM, &file, Duration::from_secs(60))))
        })
        .collect();
    for run in runs {
        let _ = run.join();
    }
}

#[test]
fn two_concurrent_runs_are_both_stopped_by_one_interrupt() {
    let base = pid_file("pair");
    let mut host = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            &helper_name("helper_runs_two_commands_at_once"),
        ])
        .env(PID_FILE_ENV, &base)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let groups: Vec<i32> = ["a", "b"]
        .into_iter()
        .map(|suffix| wait_for_pid(&PathBuf::from(format!("{}-{suffix}", base.display()))))
        .collect();

    unsafe { libc::kill(host.id() as i32, libc::SIGTERM) };
    host.wait().unwrap();

    for group in groups {
        let survived = group_has_running_member(group);
        if survived {
            unsafe { libc::kill(-group, libc::SIGKILL) };
        }
        assert!(!survived, "group {group} outlived the interrupted host");
    }
}

#[test]
#[ignore = "re-executed as a child by a_signal_during_spawn_still_stops_the_group"]
fn helper_signalled_between_reserve_and_bind() {
    let Some(pid_file) = std::env::var_os(PID_FILE_ENV) else {
        return;
    };
    let _active = ActiveGroup::reserve().unwrap();
    let _blocked = BlockedSignals::block();
    let mut group_leader = Command::new("/bin/sh");
    group_leader
        .args(["-c", "sleep 30"])
        .process_group(0)
        .stdout(Stdio::null());
    let mut child = group_leader.spawn().unwrap();
    std::fs::write(&pid_file, child.id().to_string()).unwrap();
    let sender = std::thread::spawn(|| unsafe { libc::kill(libc::getpid(), libc::SIGTERM) });
    std::thread::sleep(Duration::from_millis(300));
    _active.bind(child.id() as i32);
    sender.join().unwrap();
    let _ = child.wait();
}

#[test]
fn a_signal_during_spawn_still_stops_the_group() {
    let pids = pid_file("window");
    let mut host = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            &helper_name("helper_signalled_between_reserve_and_bind"),
        ])
        .env(PID_FILE_ENV, &pids)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let group = wait_for_pid(&pids);

    host.wait().unwrap();

    let survived = group_has_running_member(group);
    if survived {
        unsafe { libc::kill(-group, libc::SIGKILL) };
    }
    assert!(!survived, "the group outlived a signal sent during spawn");
}

#[test]
#[ignore = "re-executed as a child by a_foreign_handler_installed_during_the_run_is_left_in_place"]
fn helper_replaces_the_handler_during_a_run() {
    let Some(pid_file) = std::env::var_os(PID_FILE_ENV) else {
        return;
    };
    let pid_path = PathBuf::from(&pid_file);
    let runner = std::thread::spawn(move || {
        run(&command(
            "echo $$ > \"$1\"; sleep 1",
            &pid_path,
            Duration::from_secs(30),
        ))
    });
    wait_for_pid(Path::new(&pid_file));
    let foreign = host_hangup_handler as extern "C" fn(i32) as usize;
    unsafe { libc::signal(libc::SIGHUP, foreign) };
    runner.join().unwrap().unwrap();
    assert_eq!(installed_hangup_handler(), foreign);
}

#[test]
fn a_foreign_handler_installed_during_the_run_is_left_in_place() {
    let pids = pid_file("foreign");
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            &helper_name("helper_replaces_the_handler_during_a_run"),
        ])
        .env(PID_FILE_ENV, &pids)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();

    assert!(
        status.success(),
        "the foreign handler was overwritten: {status}"
    );
}

#[test]
#[ignore = "re-executed as a child by three_stubborn_groups_are_stopped_within_one_shared_bound"]
fn helper_runs_three_stubborn_commands() {
    let Some(base) = std::env::var_os(PID_FILE_ENV) else {
        return;
    };
    let runs: Vec<_> = ["a", "b", "c"]
        .into_iter()
        .map(|suffix| {
            let file = PathBuf::from(format!("{}-{suffix}", base.to_string_lossy()));
            std::thread::spawn(move || run(&command(IGNORES_TERM, &file, Duration::from_secs(60))))
        })
        .collect();
    for run in runs {
        let _ = run.join();
    }
}

#[test]
fn three_stubborn_groups_are_stopped_within_one_shared_bound() {
    let base = pid_file("stubborn");
    let mut host = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            &helper_name("helper_runs_three_stubborn_commands"),
        ])
        .env(PID_FILE_ENV, &base)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let groups: Vec<i32> = ["a", "b", "c"]
        .into_iter()
        .map(|suffix| wait_for_pid(&PathBuf::from(format!("{}-{suffix}", base.display()))))
        .collect();

    unsafe { libc::kill(host.id() as i32, libc::SIGTERM) };
    let mut died: Vec<Option<Instant>> = vec![None; groups.len()];
    while died.iter().any(Option::is_none) {
        for (at, group) in died.iter_mut().zip(&groups) {
            if at.is_none() && !group_has_running_member(*group) {
                *at = Some(Instant::now());
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    host.wait().unwrap();

    let first = died.iter().flatten().min().copied().unwrap();
    let last = died.iter().flatten().max().copied().unwrap();
    assert!(
        last - first < Duration::from_millis(1000),
        "the groups did not die together; a bound per group would space them by the grace: {:?}",
        last - first
    );
    assert!(groups.iter().all(|group| group_ends(*group)));
}
