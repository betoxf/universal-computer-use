use agent_desktop_core::LocatorField;

use super::super::TrayTarget;
use super::super::node_evidence::fresh;

#[test]
fn a_live_tray_node_becomes_complete_evidence_for_hydration() {
    let target = TrayTarget {
        owner: ":1.5".to_owned(),
        object_path: "/StatusNotifierItem".to_owned(),
        menu_path: None,
        entry_id: None,
        label_path: Vec::new(),
    };
    let evidence = fresh(
        "menubutton",
        LocatorField::Known("Dropbox".to_owned()),
        &target,
        vec!["offscreen".to_owned()],
        vec!["Click".to_owned()],
    );
    assert_eq!(
        evidence.role.known().map(String::as_str),
        Some("menubutton")
    );
    assert!(!evidence.states.is_unknown());
    assert!(!evidence.ref_evidence.bounds.is_unknown());
    assert!(evidence.identifiers.is_complete());
}

struct ServedItem;

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl ServedItem {
    #[zbus(property)]
    fn title(&self) -> &str {
        "Dropbox"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }

    #[zbus(property)]
    fn menu(&self) -> zbus::zvariant::OwnedObjectPath {
        "/NO_DBUSMENU".try_into().expect("a path")
    }

    fn activate(&self, _x: i32, _y: i32) {}
}

#[test]
fn an_item_on_the_session_bus_is_observed_as_one_complete_node() {
    let served = zbus::blocking::connection::Builder::session()
        .and_then(|builder| builder.serve_at("/StatusNotifierItem", ServedItem))
        .and_then(zbus::blocking::connection::Builder::build)
        .expect("an item on the session bus");
    let target = TrayTarget {
        owner: served.unique_name().expect("a unique name").to_string(),
        object_path: "/StatusNotifierItem".to_owned(),
        menu_path: None,
        entry_id: None,
        label_path: Vec::new(),
    };
    let handle = crate::tree::AtspiElement::new(":1.9", "/item", 1).into_native_handle();
    let entry = crate::tree::test_support::helpers::ref_entry("menubutton");
    let root = agent_desktop_core::ObservationRoot::Element {
        handle: &handle,
        entry: &entry,
        root_ref: None,
    };
    let deadline = agent_desktop_core::Deadline::after(10_000).expect("a deadline");
    let node = super::observe(&target, root, deadline)
        .expect("the item answers")
        .into_accessibility_tree()
        .expect("one node");
    let node = serde_json::to_value(node).expect("serializes");
    assert_eq!(node["role"], super::super::node_evidence::ITEM_ROLE);
    assert_eq!(node["name"], "Dropbox");
    assert!(node.get("bounds").is_none_or(serde_json::Value::is_null));
}
