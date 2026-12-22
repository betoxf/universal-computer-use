use std::sync::{Arc, Mutex};

use agent_desktop_core::{AdapterError, Deadline};
use zbus::zvariant::OwnedObjectPath;

use super::{write, write_counted};
use crate::actions::call::{Target, test_caps};
use crate::actions::select::select_route::is_unproven_index;
use crate::actions::write::mutation::WriteReply;
use crate::system::REGISTRY_ROOT_PATH;
use crate::system::bus::tests::connected;
use crate::tree::AtspiElement;
use crate::tree::element::ancestry;
use crate::tree::test_support::helpers::{p2p_pair, words};
use crate::tree::vocabulary::role_numbers::{LIST, LIST_ITEM};
use crate::tree::vocabulary::states::{ENABLED, SENSITIVE, SHOWING, VISIBLE};

const OWNER: &str = "org.agentdesktop.SelectFixture";
const ROWS: [&str; 2] = ["/row0", "/row1"];

#[derive(Default)]
struct Calls {
    index_reads: usize,
    selected: Vec<i32>,
}

type Shared = Arc<Mutex<Calls>>;

fn path(text: &str) -> OwnedObjectPath {
    text.try_into().expect("a fixture path")
}

fn states() -> Vec<u32> {
    words(&[ENABLED, SENSITIVE, SHOWING, VISIBLE])
}

struct Root;

#[zbus::interface(name = "org.a11y.atspi.Accessible")]
impl Root {
    fn get_interfaces(&self) -> Vec<&str> {
        vec!["org.a11y.atspi.Accessible", "org.a11y.atspi.Application"]
    }
}

struct Application(&'static str);

#[zbus::interface(name = "org.a11y.atspi.Application")]
impl Application {
    #[zbus(property)]
    fn toolkit_name(&self) -> &str {
        "GTK"
    }

    #[zbus(property)]
    fn version(&self) -> &str {
        self.0
    }
}

struct List;

#[zbus::interface(name = "org.a11y.atspi.Accessible")]
impl List {
    fn get_role(&self) -> u32 {
        LIST
    }

    fn get_state(&self) -> Vec<u32> {
        states()
    }

    fn get_interfaces(&self) -> Vec<&str> {
        vec!["org.a11y.atspi.Accessible", "org.a11y.atspi.Selection"]
    }

    fn get_children(&self) -> Vec<(String, OwnedObjectPath)> {
        ROWS.iter()
            .map(|row| (OWNER.to_owned(), path(row)))
            .collect()
    }

    fn get_child_at_index(&self, index: i32) -> (String, OwnedObjectPath) {
        (OWNER.to_owned(), path(&format!("/row{index}")))
    }
}

struct Selection {
    widgets: i32,
    calls: Shared,
}

#[zbus::interface(name = "org.a11y.atspi.Selection")]
impl Selection {
    fn select_child(&self, index: i32) -> bool {
        self.calls.lock().expect("calls").selected.push(index);
        true
    }

    fn is_child_selected(&self, index: i32) -> zbus::fdo::Result<bool> {
        if (0..self.widgets).contains(&index) {
            Ok(false)
        } else {
            Err(zbus::fdo::Error::InvalidArgs(format!("no child {index}")))
        }
    }
}

struct Row {
    index: i32,
    calls: Shared,
}

#[zbus::interface(name = "org.a11y.atspi.Accessible")]
impl Row {
    fn get_role(&self) -> u32 {
        LIST_ITEM
    }

    fn get_state(&self) -> Vec<u32> {
        states()
    }

    fn get_index_in_parent(&self) -> i32 {
        self.calls.lock().expect("calls").index_reads += 1;
        self.index
    }
}

struct Fixture {
    version: &'static str,
    widgets: i32,
}

type Write = fn(&Target<'_>, &AtspiElement) -> Result<WriteReply, AdapterError>;

fn select_second_row(fixture: Fixture, write: Write) -> (Result<WriteReply, AdapterError>, Shared) {
    let calls = Shared::default();
    let selection = Selection {
        widgets: fixture.widgets,
        calls: calls.clone(),
    };
    let rows: Vec<Row> = (0..2)
        .map(|index| Row {
            index,
            calls: calls.clone(),
        })
        .collect();
    let (client, _server) = p2p_pair(|builder| {
        let builder = builder
            .serve_at(REGISTRY_ROOT_PATH, Root)
            .expect("the root serves")
            .serve_at(REGISTRY_ROOT_PATH, Application(fixture.version))
            .expect("the application serves")
            .serve_at("/list", List)
            .expect("the list serves")
            .serve_at("/list", selection)
            .expect("the selection serves");
        rows.into_iter().fold(builder, |builder, row| {
            let at = ROWS[usize::try_from(row.index).expect("a row index")];
            builder.serve_at(at, row).expect("the row serves")
        })
    });
    let bus = connected(client);
    let mut list = AtspiElement::new(OWNER, "/list", std::process::id());
    list.set_ancestry(ancestry::of_root(&list));
    let handle = list.clone().into_native_handle();
    let target = Target {
        bus: &bus,
        caps: test_caps(),
        handle: &handle,
        element: &list,
        deadline: Deadline::after(5_000).expect("a deadline"),
    };
    let row = AtspiElement::new(OWNER, ROWS[1], std::process::id());
    (write(&target, &row), calls)
}

fn refused_before_any_write(outcome: Result<WriteReply, AdapterError>, calls: &Shared) {
    let error = outcome.expect_err("the index is unproven");
    assert!(is_unproven_index(&error), "{error:?}");
    let calls = calls.lock().expect("calls");
    assert_eq!((calls.index_reads, calls.selected.len()), (0, 0));
}

#[test]
fn a_gtk4_list_refuses_a_select_before_reading_the_row_index() {
    let gtk4 = Fixture {
        version: "4.14.5",
        widgets: 2,
    };
    let (outcome, calls) = select_second_row(gtk4, write);
    refused_before_any_write(outcome, &calls);
}

#[test]
fn a_gtk4_popup_list_with_an_unpresented_item_refuses_the_counted_select() {
    let hidden_item = Fixture {
        version: "4.14.5",
        widgets: 3,
    };
    let (outcome, calls) = select_second_row(hidden_item, write_counted);
    refused_before_any_write(outcome, &calls);
}

#[test]
fn a_proven_index_selects_the_row_it_names() {
    let gtk3 = Fixture {
        version: "3.24.41",
        widgets: 2,
    };
    let counted = Fixture {
        version: "4.14.5",
        widgets: 2,
    };
    for (fixture, write) in [(gtk3, write as Write), (counted, write_counted)] {
        let (outcome, calls) = select_second_row(fixture, write);
        assert_eq!(outcome.expect("selected"), WriteReply::Done);
        assert_eq!(calls.lock().expect("calls").selected, [1]);
    }
}
