use std::cell::Cell;

use super::*;

const INSTANCE: &str = "0123456789abcdef0123456789abcdef:10";

fn key(guid: &str, owner: &str, instance: &str) -> Option<ToolkitKey> {
    Some(ToolkitKey {
        bus_guid: guid.to_owned(),
        owner: owner.to_owned(),
        instance: instance.to_owned(),
    })
}

fn toolkit(name: &str) -> ToolkitId {
    ToolkitId {
        name: Some(name.to_owned()),
        version: None,
        ..Default::default()
    }
}

#[test]
fn a_toolkit_read_on_one_bus_never_answers_the_same_unique_name_on_another() {
    let memo = ToolkitMemo::default();
    let on_a = remembered_or_read(&memo, key("bus-a", ":1.0", INSTANCE), || toolkit("gtk"));
    let reads_on_b = Cell::new(0);
    let on_b = remembered_or_read(&memo, key("bus-b", ":1.0", INSTANCE), || {
        reads_on_b.set(reads_on_b.get() + 1);
        toolkit("Qt")
    });
    assert_eq!(on_a, toolkit("gtk"));
    assert_eq!(on_b, toolkit("Qt"));
    assert_eq!(reads_on_b.get(), 1);
}

#[test]
fn a_new_process_instance_under_the_same_owner_is_read_again() {
    let memo = ToolkitMemo::default();
    remembered_or_read(&memo, key("bus-a", ":1.0", INSTANCE), || toolkit("gtk"));
    let replaced = remembered_or_read(
        &memo,
        key("bus-a", ":1.0", "0123456789abcdef0123456789abcdef:99"),
        || toolkit("Qt"),
    );
    assert_eq!(replaced, toolkit("Qt"));
}

#[test]
fn the_same_bus_owner_and_instance_is_read_once() {
    let memo = ToolkitMemo::default();
    remembered_or_read(&memo, key("bus-a", ":1.0", INSTANCE), || toolkit("gtk"));
    let again = remembered_or_read(&memo, key("bus-a", ":1.0", INSTANCE), || {
        panic!("a remembered toolkit must not be read again")
    });
    assert_eq!(again, toolkit("gtk"));
}

#[test]
fn an_unreadable_instance_or_a_nameless_read_is_not_remembered() {
    let memo = ToolkitMemo::default();
    remembered_or_read(&memo, None, || toolkit("gtk"));
    remembered_or_read(&memo, key("bus-a", ":1.0", INSTANCE), ToolkitId::default);
    assert!(memo.lock().unwrap().entries.is_empty());
}

#[test]
fn the_memo_keeps_at_most_its_capacity_and_forgets_the_oldest_first() {
    let memo = ToolkitMemo::default();
    for number in 0..=MEMO_CAPACITY {
        remembered_or_read(
            &memo,
            key("bus-a", &format!(":1.{number}"), INSTANCE),
            || toolkit("gtk"),
        );
    }
    assert_eq!(memo.lock().unwrap().entries.len(), MEMO_CAPACITY);
    let reads = Cell::new(0);
    remembered_or_read(&memo, key("bus-a", ":1.0", INSTANCE), || {
        reads.set(reads.get() + 1);
        toolkit("gtk")
    });
    remembered_or_read(
        &memo,
        key("bus-a", &format!(":1.{MEMO_CAPACITY}"), INSTANCE),
        || {
            reads.set(reads.get() + 1);
            toolkit("gtk")
        },
    );
    assert_eq!(reads.get(), 1);
}
