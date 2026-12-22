use std::cell::Cell;

use agent_desktop_core::{Deadline, DeliverySemantics, ErrorCode};

use super::*;
use crate::tree::test_support::helpers::{read_of, words};
use crate::tree::vocabulary::role_numbers::{FRAME, PUSH_BUTTON};
use crate::tree::vocabulary::states::{MODAL, SHOWING};
use crate::tree::walk::WalkCounts;
use crate::tree::{AtspiElement, Field, ObservedRead, Walk, WalkedNode};

type Node = WalkedNode<ObservedRead>;

fn element(path: &str) -> AtspiElement {
    AtspiElement::new(":1.42", path, 42)
}

fn node(role: u32, path: &str, states: Field<Vec<u32>>, children: Vec<Node>) -> Node {
    let mut read = read_of(role, "Preferences", &[]);
    read.node.element = element(path);
    read.node.traits.states = states;
    WalkedNode {
        payload: read,
        children,
        truncated: false,
        child_count: None,
        source_index: 0,
        in_web_document: false,
    }
}

fn button(path: &str) -> Node {
    node(PUSH_BUTTON, path, Field::Present(words(&[SHOWING])), vec![])
}

fn window(path: &str, states: Field<Vec<u32>>) -> Node {
    node(FRAME, path, states, vec![button(&format!("{path}/button"))])
}

fn walk(root: Node) -> Result<Walk<ObservedRead>, AdapterError> {
    Ok(Walk {
        root,
        complete: true,
        node_count: 0,
        max_depth: 0,
        counts: WalkCounts::default(),
    })
}

fn modal() -> Field<Vec<u32>> {
    Field::Present(words(&[MODAL, SHOWING]))
}

fn quiet() -> Field<Vec<u32>> {
    Field::Present(words(&[]))
}

fn deadline() -> Deadline {
    Deadline::after(60_000).expect("a deadline")
}

fn cause_of(error: &AdapterError) -> Option<&str> {
    error.details.as_ref()?["cause"].as_str()
}

fn scan(
    walks: Vec<Result<Walk<ObservedRead>, AdapterError>>,
    frame: &str,
    protected: &[&str],
) -> Result<Option<AtspiElement>, AdapterError> {
    let frame = element(frame);
    let held: Vec<AtspiElement> = protected.iter().map(|path| element(path)).collect();
    let refs: Vec<&AtspiElement> = held.iter().collect();
    scan_windows(walks.into_iter(), &frame, &refs, deadline())
}

#[test]
fn a_parent_behind_a_showing_modal_dialog_is_blocked_and_the_dialog_admits_its_control() {
    let walks = || {
        vec![
            walk(window("/parent", quiet())),
            walk(window("/dialog", modal())),
        ]
    };
    let blocked = scan(walks(), "/parent", &["/parent/button"]).expect("read");
    assert_eq!(blocked, Some(element("/dialog")));
    let order = vec![
        walk(window("/dialog", modal())),
        walk(window("/parent", quiet())),
    ];
    assert_eq!(
        scan(order, "/dialog", &["/dialog/button"]).expect("read"),
        None
    );
}

#[test]
fn a_dialog_that_is_not_showing_modal_does_not_block() {
    for bits in [vec![MODAL], vec![SHOWING], vec![]] {
        let walks = vec![
            walk(window("/parent", quiet())),
            walk(window("/dialog", Field::Present(words(&bits)))),
        ];
        assert_eq!(
            scan(walks, "/parent", &["/parent/button"]).expect("read"),
            None
        );
    }
}

#[test]
fn a_modal_state_that_cannot_be_read_leaves_the_state_unknown() {
    for states in [
        Field::Absent,
        Field::Failed("unreadable".into()),
        Field::Present(vec![]),
    ] {
        let walks = vec![
            walk(window("/parent", quiet())),
            walk(window("/dialog", states)),
        ];
        let error = scan(walks, "/parent", &["/parent/button"]).expect_err("unknown");
        assert!(!error.permits_retry_by_default());
        assert_eq!(cause_of(&error), Some("modal_state_unknown"));
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    }
}

#[test]
fn no_window_that_holds_the_frame_leaves_the_state_unknown() {
    let error = scan(Vec::new(), "/parent", &["/parent/button"]).expect_err("no windows");
    assert_eq!(cause_of(&error), Some("modal_state_unknown"));
    let error = scan(
        vec![walk(window("/dialog", quiet()))],
        "/parent",
        &["/parent/button"],
    )
    .expect_err("another window only");
    assert_eq!(cause_of(&error), Some("modal_state_unknown"));
}

#[test]
fn a_window_that_did_not_answer_or_was_cut_short_is_unknown_not_clear() {
    let walks = vec![
        walk(window("/parent", quiet())),
        Err(AdapterError::timeout("window did not answer")),
    ];
    let error = scan(walks, "/parent", &["/parent/button"]).expect_err("unreadable");
    assert_eq!(
        error.code,
        ErrorCode::Timeout,
        "the caller maps an unreadable walk"
    );
    let mut cut = window("/dialog", modal());
    cut.child_count = Some(2);
    let walks = vec![walk(window("/parent", quiet())), walk(cut)];
    let error = scan(walks, "/parent", &["/parent/button"]).expect_err("cut");
    assert_eq!(cause_of(&error), Some("modal_state_unknown"));
    let incomplete = Walk {
        complete: false,
        ..walk(window("/parent", quiet())).expect("a walk")
    };
    let error = scan(vec![Ok(incomplete)], "/parent", &["/parent/button"]).expect_err("partial");
    assert_eq!(cause_of(&error), Some("modal_state_unknown"));
}

#[test]
fn a_nested_modal_blocks_its_enabled_sibling_and_proves_inside_membership() {
    let nested = node(FRAME, "/nested", modal(), vec![button("/inside")]);
    let parent = || {
        node(
            FRAME,
            "/parent",
            quiet(),
            vec![button("/parent/button"), nested.clone()],
        )
    };
    let outside = scan(vec![walk(parent())], "/parent", &["/parent/button"]).expect("read");
    assert_eq!(outside, Some(element("/nested")));
    let inside = scan(vec![walk(parent())], "/parent", &["/inside"]).expect("read");
    assert_eq!(inside, None);
}

#[test]
fn sibling_modal_dialogs_each_admit_their_own_control_and_block_the_window_behind_them() {
    let walks = |first: &str| {
        let mut all = vec![
            walk(window("/dialog", modal())),
            walk(window("/dialog2", modal())),
            walk(window("/parent", quiet())),
        ];
        all.sort_by_key(|walk| {
            walk.as_ref().map_or(1, |walk| {
                usize::from(walk.root.payload.node.element.path() != first)
            })
        });
        all
    };
    for dialog in ["/dialog", "/dialog2"] {
        let own = format!("{dialog}/button");
        assert_eq!(scan(walks(dialog), dialog, &[&own]).expect("read"), None);
    }
    let behind = scan(walks("/parent"), "/parent", &["/parent/button"]).expect("read");
    assert!(behind.is_some());
}

#[test]
fn a_modal_dialog_admits_its_control_without_reading_the_windows_beside_it() {
    let reads = Cell::new(0);
    let walks = [
        walk(window("/dialog2", modal())),
        walk(window("/dialog", modal())),
        Err(AdapterError::timeout("never read")),
    ]
    .into_iter()
    .inspect(|_| reads.set(reads.get() + 1));
    let frame = element("/dialog2");
    let own = element("/dialog2/button");
    let outcome = scan_windows(walks, &frame, &[&own], deadline());
    assert_eq!(outcome.expect("read"), None);
    assert_eq!(reads.get(), 1, "the window the control is in decides alone");
}
