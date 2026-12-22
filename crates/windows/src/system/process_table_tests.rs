use super::*;

#[test]
fn a_name_is_served_only_for_a_process_no_newer_than_the_table() {
    let cases = [
        (Some("a.exe"), Some(100), 100, Some("a.exe")),
        (Some("a.exe"), Some(99), 100, Some("a.exe")),
        (Some("a.exe"), Some(101), 100, None),
        (Some("a.exe"), None, 100, None),
        (None, Some(1), 100, None),
        (None, None, 100, None),
    ];
    for (name, created, captured_at, expected) in cases {
        assert_eq!(
            image_name_if_current(name, created, captured_at).as_deref(),
            expected,
            "{name:?} {created:?} {captured_at}"
        );
    }
}

#[cfg(target_os = "windows")]
#[test]
fn the_snapshot_lists_the_current_process_with_its_parent_and_image() {
    let rows = process_snapshot().expect("the table reads completely");
    let own = rows
        .iter()
        .find(|row| row.pid == ProcessId::from(std::process::id()))
        .expect("the current process is in its own table");
    assert!(!own.name.is_empty());
    assert!(u32::from(own.parent) != 0);
}

#[cfg(target_os = "windows")]
#[test]
fn the_live_image_name_finds_the_current_process() {
    let name = live_image_name(ProcessId::from(std::process::id()));
    assert!(name.is_some_and(|name| !name.is_empty()));
}
