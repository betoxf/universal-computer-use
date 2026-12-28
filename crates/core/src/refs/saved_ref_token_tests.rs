use super::saved_ref_node;
use super::test_support::{entry, node, tree_with, window};
use crate::locator::live_locator::{ObservationRoot, ObservedTree};
use crate::{ErrorCode, ProcessId, RefEntry};

fn tokened_tree(token: &str) -> ObservedTree {
    let mut tokened = node("button", "Run");
    tokened.identity.retained_object = Some(format!("token:{token}"));
    crate::adapter::observed_tree(
        &ObservationRoot::Window(&window()),
        tree_with(vec![tokened]),
    )
    .expect("the fixture observes")
}

fn saved(token: &str) -> RefEntry {
    let mut entry = entry();
    entry.process.pid = ProcessId::new(1);
    entry.process.process_instance = Some("test-instance".into());
    entry.identity.retained_object = Some(format!("token:{token}"));
    entry
}

#[test]
fn a_saved_legacy_token_finds_the_live_node_with_its_payload() {
    let observed = tokened_tree("axtok2:1:test-instance:abcd");

    let index = saved_ref_node(&saved("axtok1:abcd"), Some("axtok1:abcd"), &observed)
        .expect("the payload names the saved element");

    assert_eq!(index, 1);
    assert_eq!(
        observed.nodes[index].evidence.identifiers.element_token(),
        Some("axtok2:1:test-instance:abcd")
    );
}

#[test]
fn a_saved_legacy_token_never_finds_another_payload() {
    let observed = tokened_tree("axtok2:1:test-instance:ffff");

    let error = saved_ref_node(&saved("axtok1:abcd"), Some("axtok1:abcd"), &observed)
        .expect_err("another payload is another element");

    assert_eq!(error.code, ErrorCode::StaleRef);
    assert_eq!(error.details.unwrap()["kind"], "saved_ref_absent");
}

#[test]
fn a_saved_owned_token_needs_the_same_owner_and_payload() {
    let token = "axtok2:1:test-instance:abcd";
    let entry = saved(token);

    for live in [
        "axtok2:2:test-instance:abcd",
        "axtok2:1:another-instance:abcd",
        "axtok2:1:test-instance:ffff",
    ] {
        assert!(
            saved_ref_node(&entry, Some(token), &tokened_tree(live)).is_err(),
            "{live}"
        );
    }
    assert_eq!(
        saved_ref_node(&entry, Some(token), &tokened_tree(token)).expect("the same element"),
        1
    );
}
