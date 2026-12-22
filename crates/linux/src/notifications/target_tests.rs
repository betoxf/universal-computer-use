use super::*;
use crate::notifications::peer::Rig;
use crate::notifications::stage::{element, log, reading, spec};
use crate::tree::test_support::helpers::deadline;
use agent_desktop_core::ErrorCode;
use agent_desktop_core::NotificationInfo;

fn wanted<'a>(app_filter: Option<&'a str>, identity: &'a NotificationIdentity) -> Wanted<'a> {
    Wanted {
        index: 1,
        app_filter,
        identity,
    }
}

#[test]
fn an_empty_identity_accepts_the_entry() {
    let world = Rig::new(&log(), vec![reading(&[spec("A", "one")])]);
    let any = NotificationIdentity::default();
    assert!(locate(&world.shell(), wanted(None, &any), deadline(1_000)).is_ok());
}

#[test]
fn an_app_filter_that_does_not_match_the_entry_is_not_found() {
    let world = Rig::new(&log(), vec![reading(&[spec("A", "one")])]);
    let any = NotificationIdentity::default();
    let error = locate(&world.shell(), wanted(Some("zzz"), &any), deadline(1_000))
        .err()
        .expect("none");
    assert_eq!(error.code, ErrorCode::NotificationNotFound);
}

#[test]
fn the_same_words_on_another_object_are_not_the_entry_that_was_read_first() {
    let first = Rig::new(&log(), vec![reading(&[spec("A", "one")])]);
    let any = NotificationIdentity::default();
    let located = locate(&first.shell(), wanted(None, &any), deadline(1_000)).expect("located");
    let rebuilt = Rig::new(
        &log(),
        vec![reading(&[spec("A", "one").object("A:one#new")])],
    );
    let error = reconfirm(
        &rebuilt.shell(),
        wanted(None, &any),
        located.entry(),
        deadline(1_000),
    )
    .err()
    .expect("another object");
    assert_eq!(error.code, ErrorCode::NotificationNotFound);
}

fn entry(index: usize, app: &str, title: &str, object: &str) -> Entry {
    Entry {
        info: NotificationInfo {
            index,
            app_name: app.to_owned(),
            title: title.to_owned(),
            body: None,
            actions: Vec::new(),
        },
        node: element(object),
        header: Vec::new(),
        actions: Vec::new(),
    }
}

#[test]
fn bystanders_are_found_by_object_and_never_by_words() {
    let target = entry(1, "M", "a", "/one");
    let before = [
        target.clone(),
        entry(2, "M", "a", "/two"),
        entry(3, "C", "b", "/three"),
    ];
    let after = [entry(1, "M", "a", "/two")];
    let gone = bystanders(&before, &after, &target);
    assert_eq!(gone.len(), 1);
    assert_eq!(gone[0].node.path(), "/three");
}

#[test]
fn an_object_is_held_by_its_path_and_not_by_its_words() {
    let list = [entry(1, "M", "a", "/two")];
    assert!(holds(&list, &element("/two")));
    assert!(!holds(&list, &element("/one")));
}

#[test]
fn a_slow_first_read_after_a_press_is_an_answer_not_a_daemon_that_stopped() {
    use std::time::{Duration, Instant};
    let world = Rig::new(&log(), vec![reading(&[spec("A", "one")])]);
    let mut shell = world.shell();
    let live = shell.read;
    shell.read = Box::new(move |deadline| {
        std::thread::sleep(Duration::from_millis(300));
        live(deadline)
    });
    let started = Instant::now();

    let listing = settle_read(&shell, deadline(5_000), Duration::from_millis(100), |_| {
        false
    })
    .expect("the daemon answered, slowly");

    assert_eq!(listing.len(), 1);
    assert!(started.elapsed() < Duration::from_secs(2));
}
