use super::*;

fn row(pid: u32, parent: u32) -> ProcessRow {
    ProcessRow {
        pid: ProcessId::from(pid),
        parent: ProcessId::from(parent),
        name: "probe.exe".into(),
    }
}

#[test]
fn every_sight_moves_a_polling_watch_to_its_one_end_state() {
    assert_eq!(Watch::Polling.advance(Sight::NoWindow), Watch::Polling);
    assert_eq!(Watch::Polling.advance(Sight::Window), Watch::WindowSeen);
    assert_eq!(
        Watch::Polling.advance(Sight::NothingLeftRunning),
        Watch::LauncherFinished
    );
    assert_eq!(Watch::Polling.advance(Sight::OutOfTime), Watch::TimedOut);
}

#[test]
fn an_ended_watch_ignores_every_later_sight() {
    for ended in [Watch::WindowSeen, Watch::LauncherFinished, Watch::TimedOut] {
        for sight in [
            Sight::Window,
            Sight::NoWindow,
            Sight::NothingLeftRunning,
            Sight::OutOfTime,
        ] {
            assert_eq!(ended.advance(sight), ended);
        }
    }
}

#[test]
fn zero_wait_never_polls_after_first_observation() {
    assert!(!should_poll_after_first_observation(0));
    assert!(should_poll_after_first_observation(1));
}

#[test]
fn descendants_follow_parent_links_through_started_processes() {
    let rows = [
        row(10, 1),
        row(11, 10),
        row(12, 11),
        row(20, 1),
        row(21, 20),
    ];

    let started = descendants(&rows, ProcessId::from(10), 10_000, |_| Some(10_000));

    assert_eq!(started, vec![ProcessId::from(11), ProcessId::from(12)]);
}

#[test]
fn descendants_ignore_preexisting_processes_on_a_reused_parent_pid() {
    let rows = [row(10, 1), row(11, 10), row(12, 10)];

    let started = descendants(&rows, ProcessId::from(10), 20_000, |pid| match pid {
        11 => Some(1_000),
        12 => Some(20_050),
        _ => None,
    });

    assert_eq!(started, vec![ProcessId::from(12)]);
}

#[test]
fn a_process_with_nothing_started_has_no_descendants() {
    let rows = [row(10, 1), row(20, 1)];

    assert!(descendants(&rows, ProcessId::from(10), 10_000, |_| Some(10_000)).is_empty());
}

#[test]
fn a_parent_cycle_ends_instead_of_looping() {
    let rows = [row(10, 11), row(11, 10), row(0, 0)];

    assert_eq!(
        descendants(&rows, ProcessId::from(10), 10_000, |_| Some(10_000)),
        vec![ProcessId::from(11)]
    );
    assert!(descendants(&rows, ProcessId::from(0), 10_000, |_| Some(10_000)).is_empty());
}

#[test]
fn a_forwardable_launch_keeps_looking_for_the_forwarded_window_after_its_launcher_exits() {
    let exited = Instant::now();

    assert!(forward_search_over(false, exited, exited));
    assert!(!forward_search_over(true, exited, exited));
    assert!(forward_search_over(true, exited, exited + FORWARD_GRACE));
}

#[test]
fn a_forwardable_launch_looks_for_the_image_its_process_runs() {
    let pid = ProcessId::from(std::process::id());
    let started_from = Path::new("no-such-launcher.exe");
    let resident = Resident::of_launch(started_from, pid, HashSet::new());
    let running = std::env::current_exe().expect("the test knows its own image");
    assert!(same_file(&resident.image, &running));
}

#[test]
fn a_matching_image_is_considered_the_same_launch_target() {
    let resident = std::env::current_exe().expect("the test knows its own image");

    assert!(matches_resident(
        Some(&resident),
        None,
        &resident,
        Some("family")
    ));
}

#[test]
fn an_unpackaged_launch_rejects_a_different_packaged_image() {
    let resident = std::env::current_exe().expect("the test knows its own image");
    let candidate = resident.with_file_name("different.exe");

    assert!(!matches_resident(
        Some(&candidate),
        Some("family"),
        &resident,
        None
    ));
}

#[test]
fn packaged_launches_match_across_images_when_the_family_matches_case_insensitively() {
    let resident = std::env::current_exe().expect("the test knows its own image");
    let candidate = resident.with_file_name("different.exe");

    assert!(matches_resident(
        Some(&candidate),
        Some("contoso.app"),
        &resident,
        Some("CONTOSO.APP")
    ));
}

#[test]
fn packaged_launches_reject_different_or_missing_families() {
    let resident = std::env::current_exe().expect("the test knows its own image");
    let candidate = resident.with_file_name("different.exe");

    assert!(!matches_resident(
        Some(&candidate),
        Some("contoso.app"),
        &resident,
        Some("other.app")
    ));
    assert!(!matches_resident(
        Some(&candidate),
        None,
        &resident,
        Some("contoso.app")
    ));
}

#[test]
fn the_current_process_has_no_package_family_name() {
    let pid = ProcessId::from(std::process::id());

    assert_eq!(package_family_name(pid), None);
}

#[test]
fn a_launch_keeps_its_starting_path_when_the_launched_image_is_unreadable() {
    let started_from = Path::new("launcher.exe");
    let resident = Resident::of_launch(started_from, ProcessId::from(u32::MAX), HashSet::new());
    assert_eq!(resident.image, started_from);
}
