//! The stacking order one command read, kept while its surface scope is open.

use std::cell::RefCell;

use super::types::StackingSnapshot;

type Held = Option<Option<(u32, StackingSnapshot)>>;

thread_local! {
    static HELD: RefCell<Held> = const { RefCell::new(None) };
}

pub(crate) fn begin() {
    HELD.with(|held| *held.borrow_mut() = Some(None));
}

pub(crate) fn end() {
    HELD.with(|held| *held.borrow_mut() = None);
}

pub(crate) fn forget() {
    HELD.with(|held| {
        if let Some(slot) = held.borrow_mut().as_mut() {
            *slot = None;
        }
    });
}

pub(crate) fn recall(client: u32) -> Option<StackingSnapshot> {
    HELD.with(|held| {
        held.borrow()
            .as_ref()?
            .as_ref()
            .filter(|(id, _)| *id == client)
            .map(|(_, snapshot)| snapshot.clone())
    })
}

pub(crate) fn keep(client: u32, snapshot: &StackingSnapshot) {
    HELD.with(|held| {
        if let Some(slot) = held.borrow_mut().as_mut() {
            *slot = Some((client, snapshot.clone()));
        }
    });
}
