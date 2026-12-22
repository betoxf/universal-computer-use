use super::*;
use crate::notifications::peer::Rig;
use crate::notifications::stage::DaemonFailure;
use crate::notifications::stage::{Spec, log, reading, spec};
use crate::tree::test_support::helpers::deadline;
use agent_desktop_core::InteractionPolicy;

fn world_of(specs: &[Spec]) -> Rig {
    Rig::new(&log(), vec![reading(specs)])
}

#[test]
fn identical_entries_keep_two_indices() {
    let world = world_of(&[spec("Mail", "Same"), spec("Mail", "Same")]);
    let listed = list_in(
        &world.shell(),
        &NotificationFilter::default(),
        InteractionPolicy::headless(),
        deadline(5_000),
        None,
    )
    .expect("listed");
    assert_eq!(
        listed.iter().map(|info| info.index).collect::<Vec<_>>(),
        vec![1, 2]
    );
}

#[test]
fn a_filter_keeps_the_index_the_unfiltered_list_gave() {
    let world = world_of(&[spec("Mail", "a"), spec("Chat", "b"), spec("Files", "c")]);
    let filter = NotificationFilter {
        app: Some("chat".to_owned()),
        ..NotificationFilter::default()
    };
    let listed = list_in(
        &world.shell(),
        &filter,
        InteractionPolicy::headless(),
        deadline(5_000),
        None,
    )
    .expect("listed");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].index, 2);
}

#[test]
fn the_limit_applies_after_the_filter() {
    let world = world_of(&[spec("Mail", "a"), spec("Chat", "b"), spec("Chat", "c")]);
    let filter = NotificationFilter {
        app: Some("chat".to_owned()),
        limit: Some(1),
        ..NotificationFilter::default()
    };
    let listed = list_in(
        &world.shell(),
        &filter,
        InteractionPolicy::headless(),
        deadline(5_000),
        None,
    )
    .expect("listed");
    assert_eq!(
        listed.iter().map(|info| info.index).collect::<Vec<_>>(),
        vec![2]
    );
}

#[test]
fn the_text_filter_matches_title_body_and_app() {
    let world = world_of(&[spec("Mail", "Invoice").body("due"), spec("Chat", "hi")]);
    let filter = NotificationFilter {
        text: Some("DUE".to_owned()),
        ..NotificationFilter::default()
    };
    let listed = list_in(
        &world.shell(),
        &filter,
        InteractionPolicy::headless(),
        deadline(5_000),
        None,
    )
    .expect("listed");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].title, "Invoice");
}

#[test]
fn a_proven_container_without_entries_is_an_empty_list() {
    let world = world_of(&[]);
    assert!(
        list_in(
            &world.shell(),
            &NotificationFilter::default(),
            InteractionPolicy::headless(),
            deadline(5_000),
            None
        )
        .expect("listed")
        .is_empty()
    );
}

#[test]
fn a_cut_short_read_is_an_error_and_never_a_prefix() {
    let mut read = reading(&[spec("Mail", "a")]);
    read.vanished.push("/Mail_a/title".to_owned());
    let world = Rig::new(&log(), vec![read]);
    assert!(
        list_in(
            &world.shell(),
            &NotificationFilter::default(),
            InteractionPolicy::headless(),
            deadline(5_000),
            None
        )
        .is_err()
    );
}

#[test]
fn an_absent_notification_service_blocks_listing_before_the_shell_tree_is_read() {
    let log = log();
    let mut world = Rig::new(&log, vec![reading(&[spec("Mail", "a")])]);
    world.faults.daemon = Some(DaemonFailure::Absent);
    let error = list_in(
        &world.shell(),
        &NotificationFilter::default(),
        InteractionPolicy::headless(),
        deadline(5_000),
        None,
    )
    .expect_err("error");
    assert_eq!(
        error.code,
        agent_desktop_core::ErrorCode::PlatformNotSupported
    );
    assert_eq!(error.details.expect("details")["daemon"], "absent");
    assert!(log.borrow().is_empty());
}

#[test]
fn an_unproven_notification_service_blocks_listing_with_its_own_error() {
    let log = log();
    let mut world = Rig::new(&log, vec![reading(&[spec("Mail", "a")])]);
    world.faults.daemon = Some(DaemonFailure::Unsupported);
    let error = list_in(
        &world.shell(),
        &NotificationFilter::default(),
        InteractionPolicy::headless(),
        deadline(5_000),
        None,
    )
    .expect_err("error");
    assert_eq!(
        error.code,
        agent_desktop_core::ErrorCode::PlatformNotSupported
    );
    assert_eq!(error.details.expect("details")["daemon"], "unsupported");
    assert!(log.borrow().is_empty());
}

#[test]
fn an_entry_whose_labels_have_not_filled_in_yet_is_read_again() {
    let mut half = reading(&[spec("Mail", "hello")]);
    half.rename("hello", "");
    let good = reading(&[spec("Mail", "hello")]);
    let world = Rig::new(&log(), vec![half, good]).staged_by_reads();
    let listed = list_in(
        &world.shell(),
        &NotificationFilter::default(),
        InteractionPolicy::headless(),
        deadline(5_000),
        None,
    )
    .expect("listed");
    assert_eq!(listed[0].title, "hello");
}

#[test]
fn a_read_cut_short_by_a_vanishing_node_is_read_again() {
    let mut cut = reading(&[spec("Mail", "hello")]);
    cut.vanished.push("/Mail_hello/title".to_owned());
    let good = reading(&[spec("Mail", "hello")]);
    let world = Rig::new(&log(), vec![cut, good]).staged_by_reads();
    let listed = list_in(
        &world.shell(),
        &NotificationFilter::default(),
        InteractionPolicy::headless(),
        deadline(5_000),
        None,
    )
    .expect("listed");
    assert_eq!(listed[0].title, "hello");
}

#[test]
fn an_entry_that_stays_unreadable_is_an_error_after_the_retries() {
    let mut half = reading(&[spec("Mail", "hello")]);
    half.rename("hello", "");
    let world = Rig::new(&log(), vec![half]);
    let error = list_in(
        &world.shell(),
        &NotificationFilter::default(),
        InteractionPolicy::headless(),
        deadline(5_000),
        None,
    )
    .expect_err("error");
    assert_eq!(error.code, agent_desktop_core::ErrorCode::Internal);
}

fn first_entry(specs: &[Spec]) -> Entry {
    let walked = reading(specs).walk();
    extract(&walked, roots(&walked)[0], 1).expect("an entry")
}

#[test]
fn open_and_closed_shapes_give_the_same_fields() {
    let closed = first_entry(&[spec("Mail", "Hello").body("World")]);
    let open = first_entry(&[spec("Mail", "Hello").body("World").time("5 minutes ago")]);
    assert_eq!(closed.info.app_name, open.info.app_name);
    assert_eq!(closed.info.title, open.info.title);
    assert_eq!(closed.info.body, open.info.body);
    assert_eq!(open.info.title, "Hello");
}

#[test]
fn an_empty_body_is_none_and_a_long_body_is_whole() {
    assert_eq!(first_entry(&[spec("Mail", "Hi")]).info.body, None);
    let long: &'static str = Box::leak("x".repeat(700).into_boxed_str());
    let entry = first_entry(&[spec("Mail", "Hi").body(long)]);
    assert_eq!(entry.info.body.as_deref().map(str::len), Some(700));
}

#[test]
fn rtl_and_emoji_text_survive() {
    let entry = first_entry(&[spec("البريد", "مرحبا 🎉").body("שלום")]);
    assert_eq!(entry.info.app_name, "البريد");
    assert_eq!(entry.info.title, "مرحبا 🎉");
    assert_eq!(entry.info.body.as_deref(), Some("שלום"));
}

#[test]
fn actions_are_the_named_buttons_and_their_labels_do_not_leak_into_the_text() {
    let entry = first_entry(&[spec("Mail", "Hi").body("b").actions(&["Run A", "Run B"])]);
    assert_eq!(entry.info.actions, vec!["Run A", "Run B"]);
    assert_eq!(entry.info.body.as_deref(), Some("b"));
}

#[test]
fn a_two_label_entry_keeps_a_time_shaped_title() {
    let entry = first_entry(&[spec("Clock", "Just now")]);
    assert_eq!(entry.info.title, "Just now");
}

#[test]
fn an_entry_with_no_title_is_none() {
    let walked = reading(&[spec("Mail", "")]).walk();
    assert!(extract(&walked, roots(&walked)[0], 1).is_none());
}

#[test]
fn the_age_label_is_dropped_by_its_place_in_the_header_in_any_language() {
    for time in ["5 minutes ago", "5分前", "منذ 5 دقائق", "vor 5 Minuten"] {
        let entry = first_entry(&[spec("Mail", "Hi").body("b").time(time)]);
        assert_eq!(entry.info.app_name, "Mail", "{time}");
        assert_eq!(entry.info.title, "Hi", "{time}");
        assert_eq!(entry.info.body.as_deref(), Some("b"), "{time}");
    }
}

#[test]
fn the_header_is_found_by_its_buttons_and_close_is_tried_last_button_first() {
    let entry = first_entry(&[spec("Mail", "Hi")]);
    let order: Vec<&str> = entry
        .close_candidates()
        .map(|control| control.element.path())
        .collect();
    assert_eq!(order, vec!["/Mail_Hi/close", "/Mail_Hi/expand"]);
    assert_eq!(
        entry.expand().expect("expand").element.path(),
        "/Mail_Hi/expand"
    );
    assert_eq!(entry.node.path(), "/Mail_Hi");
}

#[test]
fn a_header_with_one_button_proves_no_expand_control() {
    let entry = first_entry(&[spec("Mail", "Hi").header_buttons(1)]);
    assert!(entry.expand().is_none());
    assert_eq!(entry.close_candidates().count(), 1);
}

#[test]
fn an_entry_with_no_header_buttons_has_no_provable_fields() {
    let walked = reading(&[spec("Mail", "Hi").header_buttons(0)]).walk();
    assert!(extract(&walked, roots(&walked)[0], 1).is_none());
}

#[test]
fn notification_nodes_nested_in_another_are_not_entries_of_their_own() {
    let mut walked = reading(&[spec("Mail", "a"), spec("Chat", "b")]).walk();
    let siblings = roots(&walked);
    assert_eq!(siblings.len(), 2);
    let (outer, inner) = (siblings[0], siblings[1]);
    let old_parent = walked.visits[inner].parent.expect("a parent");
    walked.visits[old_parent]
        .children
        .retain(|child| *child != inner);
    walked.visits[inner].parent = Some(outer);
    walked.visits[outer].children.push(inner);
    assert_eq!(roots(&walked), vec![outer]);
}
