use super::*;

fn stems(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn machine_wide_claims_take_turns_in_arrival_order() {
    let mut queue = ScopedLeaseQueue::new();
    let holder = queue.enqueue(&[]);
    let waiter = queue.enqueue(&[]);
    assert!(!queue.try_grant(waiter));
    assert!(queue.try_grant(holder));
    assert!(!queue.try_grant(waiter));

    queue.release(holder);
    let returning = queue.enqueue(&[]);
    assert!(!queue.try_grant(returning));
    assert!(queue.try_grant(waiter));
}

#[test]
fn claims_on_different_applications_are_held_together() {
    let mut queue = ScopedLeaseQueue::new();
    let notes = queue.enqueue(&stems(&["b-notes", "p-1"]));
    let mail = queue.enqueue(&stems(&["b-mail", "p-2"]));

    assert!(queue.try_grant(notes));
    assert!(queue.try_grant(mail));
}

#[test]
fn one_shared_stem_is_the_same_application() {
    let mut queue = ScopedLeaseQueue::new();
    let named = queue.enqueue(&stems(&["b-notes", "p-1"]));
    let by_pid = queue.enqueue(&stems(&["p-1"]));
    let other_instance = queue.enqueue(&stems(&["b-notes", "p-9"]));
    assert!(queue.try_grant(named));

    assert!(!queue.try_grant(by_pid));
    assert!(!queue.try_grant(other_instance));
    queue.release(named);
    assert!(queue.try_grant(by_pid));
    assert!(queue.try_grant(other_instance));
}

#[test]
fn an_application_claim_does_not_pass_a_waiting_machine_wide_claim() {
    let mut queue = ScopedLeaseQueue::new();
    let notes = queue.enqueue(&stems(&["p-1"]));
    assert!(queue.try_grant(notes));
    let machine = queue.enqueue(&[]);
    let mail = queue.enqueue(&stems(&["p-2"]));

    assert!(!queue.try_grant(mail));
    queue.release(notes);
    assert!(!queue.try_grant(mail));
    assert!(queue.try_grant(machine));
    assert!(!queue.try_grant(mail));
    queue.release(machine);
    assert!(queue.try_grant(mail));
}

#[test]
fn an_abandoned_claim_blocks_nobody_and_is_never_granted() {
    let mut queue = ScopedLeaseQueue::new();
    let gone = queue.enqueue(&[]);
    let next = queue.enqueue(&stems(&["p-1"]));
    queue.abandon(gone);

    assert!(queue.try_grant(next));
    assert!(!queue.try_grant(gone));
}
