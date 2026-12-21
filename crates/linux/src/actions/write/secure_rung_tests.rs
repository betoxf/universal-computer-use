use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use agent_desktop_core::{AdapterError, Deadline, DeliveryObservation, DeliveryOutcome};

use crate::actions::call::{Target, test_caps};
use crate::actions::write::text_write::{LiveText, insert_rungs, replace_rungs};
use crate::system::bus::tests::connected;
use crate::tree::AtspiElement;
use crate::tree::element::ancestry;
use crate::tree::test_support::helpers::{p2p_pair, words};
use crate::tree::vocabulary::role_numbers::PASSWORD_TEXT;
use crate::tree::vocabulary::states::{EDITABLE, ENABLED, SENSITIVE, SHOWING, VISIBLE};

const SECRET: &str = "hunter2-correct-horse";
const FIELD: &str = "/field";

#[derive(Default)]
struct Counts {
    node_reads: AtomicUsize,
    text_reads: AtomicUsize,
    writes: AtomicUsize,
}

impl Counts {
    fn seen(&self) -> (usize, usize, usize) {
        (
            self.node_reads.load(Ordering::SeqCst),
            self.text_reads.load(Ordering::SeqCst),
            self.writes.load(Ordering::SeqCst),
        )
    }
}

struct Node(Arc<Counts>);

#[zbus::interface(name = "org.a11y.atspi.Accessible")]
impl Node {
    fn get_role(&self) -> u32 {
        self.0.node_reads.fetch_add(1, Ordering::SeqCst);
        PASSWORD_TEXT
    }

    fn get_state(&self) -> Vec<u32> {
        words(&[EDITABLE, ENABLED, SENSITIVE, SHOWING, VISIBLE])
    }

    fn get_interfaces(&self) -> Vec<&str> {
        vec![
            "org.a11y.atspi.Accessible",
            "org.a11y.atspi.Text",
            "org.a11y.atspi.EditableText",
        ]
    }
}

struct Text(Arc<Counts>);

#[zbus::interface(name = "org.a11y.atspi.Text")]
impl Text {
    #[zbus(property)]
    fn caret_offset(&self) -> i32 {
        0
    }

    #[zbus(property)]
    fn character_count(&self) -> i32 {
        self.0.text_reads.fetch_add(1, Ordering::SeqCst);
        i32::try_from(SECRET.chars().count()).unwrap_or(i32::MAX)
    }

    fn get_text(&self, _start: i32, _end: i32) -> String {
        self.0.text_reads.fetch_add(1, Ordering::SeqCst);
        SECRET.to_owned()
    }

    fn get_n_selections(&self) -> i32 {
        0
    }
}

struct Editable(Arc<Counts>);

#[zbus::interface(name = "org.a11y.atspi.EditableText")]
impl Editable {
    fn set_text_contents(&self, _text: &str) -> bool {
        self.0.writes.fetch_add(1, Ordering::SeqCst);
        true
    }

    fn delete_text(&self, _start: i32, _end: i32) -> bool {
        self.0.writes.fetch_add(1, Ordering::SeqCst);
        true
    }

    fn insert_text(&self, _position: i32, _text: &str, _length: i32) -> bool {
        self.0.writes.fetch_add(1, Ordering::SeqCst);
        true
    }
}

#[derive(Debug, Clone, Copy)]
enum Rung {
    Set,
    Rewrite,
    Insert,
}

fn drive(
    rung: Rung,
    secure: bool,
) -> (Result<DeliveryOutcome, AdapterError>, (usize, usize, usize)) {
    let counts = Arc::new(Counts::default());
    let (client, _server) = p2p_pair(|builder| {
        builder
            .serve_at(FIELD, Node(counts.clone()))
            .expect("the node serves")
            .serve_at(FIELD, Text(counts.clone()))
            .expect("the text serves")
            .serve_at(FIELD, Editable(counts.clone()))
            .expect("the editable text serves")
    });
    let bus = connected(client);
    let mut element = AtspiElement::new("org.agentdesktop.SecureField", FIELD, std::process::id());
    element.set_ancestry(ancestry::of_root(&element));
    let handle = element.clone().into_native_handle();
    let target = Target {
        bus: &bus,
        caps: test_caps(),
        handle: &handle,
        element: &element,
        deadline: Deadline::after(5_000).expect("a deadline"),
    };
    let live = LiveText { target: &target };
    let (mut rungs, index) = match rung {
        Rung::Set => (replace_rungs(&live, SECRET, secure), 0),
        Rung::Rewrite => (replace_rungs(&live, SECRET, secure), 1),
        Rung::Insert => (insert_rungs(&live, SECRET, secure), 0),
    };
    let outcome = (rungs[index].run)();
    drop(rungs);
    (outcome, counts.seen())
}

#[test]
fn a_secure_set_writes_the_field_and_never_reads_it() {
    let (outcome, (node_reads, text_reads, writes)) = drive(Rung::Set, true);
    assert_eq!(
        outcome.expect("delivered"),
        DeliveryOutcome::Delivered(DeliveryObservation::Unread)
    );
    assert_eq!((node_reads, text_reads, writes), (0, 0, 1));
}

#[test]
fn a_secure_rewrite_stops_before_any_read_or_write() {
    let (outcome, seen) = drive(Rung::Rewrite, true);
    assert_eq!(
        outcome.expect("not delivered"),
        DeliveryOutcome::NotDelivered
    );
    assert_eq!(seen, (0, 0, 0));
}

#[test]
fn a_secure_insert_writes_at_the_caret_and_never_reads_the_field() {
    let (outcome, seen) = drive(Rung::Insert, true);
    assert_eq!(
        outcome.expect("delivered"),
        DeliveryOutcome::Delivered(DeliveryObservation::Unread)
    );
    assert_eq!(seen, (0, 0, 1));
}

#[test]
fn every_rung_reads_the_field_when_it_is_not_secure() {
    for rung in [Rung::Set, Rung::Rewrite, Rung::Insert] {
        let (_, (node_reads, text_reads, _)) = drive(rung, false);
        assert!(node_reads > 0, "{rung:?} read the field {node_reads} times");
        assert_eq!(text_reads, 0, "{rung:?}: a password role has no value read");
    }
}
