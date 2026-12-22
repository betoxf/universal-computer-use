use agent_desktop_core::ErrorCode;

use crate::tree::resolve::resolve;
use crate::tree::resolve::resolve_fake::{FRAME_PATH, Fake, RoleAnswer, deadline, node};
use crate::tree::vocabulary::role_numbers::{LIST, LIST_ITEM, PANEL, PUSH_BUTTON};

fn unlisted_button_answer(
    unlisted: (&str, &str),
    actions: &[&str],
    answer: RoleAnswer,
) -> (String, Option<u64>, usize) {
    let mut fake = Fake::new();
    fake.add(FRAME_PATH, "/toolbar", node(PANEL, "toolbar", 800, 40));
    fake.add("/toolbar", "/ok1", node(PUSH_BUTTON, "OK", 30, 30));
    let mut entry = fake.entry_of("/ok1", false);
    entry.identity.retained_object = Some(fake.token_of("/ok1"));
    entry.capabilities.available_actions = actions.iter().map(|a| (*a).to_owned()).collect();
    let (parent, child) = unlisted;
    fake.nodes
        .get_mut(parent)
        .expect("parent")
        .children
        .retain(|path| path != child);
    fake.faults.role_answers.insert(child.to_owned(), answer);
    let error = resolve(&mut fake, &entry, deadline()).expect_err("refused");
    assert_eq!(error.code, ErrorCode::StaleRef);
    let details = error.details.expect("the refusal has details");
    (
        details["reason"].as_str().unwrap_or_default().to_owned(),
        details.get("depth").and_then(serde_json::Value::as_u64),
        fake.reads.destroyed,
    )
}

#[test]
fn a_destroyed_button_that_still_answers_its_role_emits_the_dead_marker() {
    let answer = unlisted_button_answer(("/toolbar", "/ok1"), &["Click"], RoleAnswer::Destroyed);
    assert_eq!(answer, ("dead".to_owned(), Some(2), 1));
}

#[test]
fn a_live_button_its_parent_no_longer_lists_keeps_the_chain_break() {
    let answer = unlisted_button_answer(("/toolbar", "/ok1"), &["Click"], RoleAnswer::Answers);
    assert_eq!(answer, ("chain".to_owned(), Some(2), 1));
}

#[test]
fn an_element_that_recorded_no_action_is_never_judged_by_its_name_and_states() {
    let answer = unlisted_button_answer(("/toolbar", "/ok1"), &[], RoleAnswer::Destroyed);
    assert_eq!(answer, ("chain".to_owned(), Some(2), 0));
}

#[test]
fn an_unlisted_ancestor_is_judged_by_its_role_call_alone() {
    let answer =
        unlisted_button_answer((FRAME_PATH, "/toolbar"), &["Click"], RoleAnswer::Destroyed);
    assert_eq!(answer, ("chain".to_owned(), Some(1), 0));
}

#[test]
fn a_destroyed_nameless_row_with_content_is_never_a_dead_marker() {
    let mut fake = Fake::new();
    fake.add(FRAME_PATH, "/list", node(LIST, "", 800, 600));
    let mut row = node(LIST_ITEM, "", 800, 20);
    row.content = Some("Item 001".to_owned());
    fake.add("/list", "/row1", row);
    let mut entry = fake.entry_of("/row1", false);
    entry.identity.retained_object = Some(fake.token_of("/row1"));
    entry.capabilities.available_actions = vec!["Click".to_owned()];
    fake.nodes
        .get_mut("/list")
        .expect("list")
        .children
        .retain(|path| path != "/row1");
    fake.faults
        .role_answers
        .insert("/row1".to_owned(), RoleAnswer::Destroyed);

    let error = resolve(&mut fake, &entry, deadline()).expect_err("refused");
    assert_eq!(error.code, ErrorCode::StaleRef);
    let details = error.details.expect("the refusal has details");
    assert_eq!(details["reason"], "content");
    assert_eq!(details["depth"], 2);
}
