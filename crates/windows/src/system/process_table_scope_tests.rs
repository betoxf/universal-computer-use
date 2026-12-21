use super::*;

#[test]
fn outside_a_scope_nothing_is_served() {
    assert_eq!(scoped_image_name(ProcessId::from(std::process::id())), None);
}

#[test]
fn the_scope_closes_when_the_body_returns_and_a_nested_scope_joins_it() {
    within_listing(|| {
        within_listing(|| {});
        SCOPE.with(|scope| assert!(matches!(*scope.borrow(), Scope::Open(_))));
    });
    SCOPE.with(|scope| assert!(matches!(*scope.borrow(), Scope::Inactive)));
}

#[test]
fn the_scope_closes_when_the_body_panics() {
    let caught = std::panic::catch_unwind(|| within_listing(|| panic!("body failed")));
    assert!(caught.is_err());
    SCOPE.with(|scope| assert!(matches!(*scope.borrow(), Scope::Inactive)));
}

#[cfg(target_os = "windows")]
#[test]
fn the_scope_serves_the_current_process_name_from_one_table() {
    let live = crate::system::process_table::live_image_name(ProcessId::from(std::process::id()));
    let scoped = within_listing(|| scoped_image_name(ProcessId::from(std::process::id())));
    assert_eq!(scoped, live);
    assert!(scoped.is_some());
}

#[test]
fn a_pid_recycled_between_two_lookups_is_not_served_from_the_table() {
    let pid = ProcessId::new(4_242);
    within_listing(|| {
        SCOPE.with(|scope| {
            *scope.borrow_mut() = Scope::Open(Some(Captured {
                captured_at_ticks: 1_000,
                images: HashMap::from([(4_242, "before.exe".to_string())]),
            }));
        });
        assert_eq!(
            scoped_image_name_with(pid, |_| Some(900)).as_deref(),
            Some("before.exe"),
            "a process that existed before the table was read is served from it"
        );
        assert_eq!(
            scoped_image_name_with(pid, |_| Some(1_100)),
            None,
            "a process that started after the table was read must fall back to a fresh read"
        );
    });
}
