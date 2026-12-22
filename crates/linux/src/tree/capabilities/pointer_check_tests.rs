use crate::system::display::session_capabilities::{
    DesktopTransport, DisplayCause, SessionCapabilities,
};
use crate::tree::capabilities::action_names::capabilities_in;
use crate::tree::properties::node_read::COMPONENT_INTERFACE;
use crate::tree::test_support::helpers::{read_of, words};
use crate::tree::vocabulary::role_numbers::{CHECK_BOX, PUSH_BUTTON, RADIO_BUTTON};
use crate::tree::vocabulary::states::{FOCUSABLE, SENSITIVE};
use crate::tree::{Field, RawNode};

fn x11() -> SessionCapabilities {
    SessionCapabilities::for_test(DesktopTransport::X11Native(":0".to_owned()), None)
}

fn node(role: u32, states: &[u32], interfaces: &[&str], names: &[&str]) -> RawNode {
    let mut node = read_of(role, "n", names).node;
    node.traits.states = Field::Present(words(states));
    node.traits.interfaces = Field::Present(interfaces.iter().map(|i| (*i).to_owned()).collect());
    node.properties.child_count = Field::Present(0);
    node
}

fn tokens(node: &RawNode, session: &SessionCapabilities) -> Vec<String> {
    match capabilities_in(node, session) {
        agent_desktop_core::LocatorField::Known(tokens) => tokens,
        other => panic!("tokens unread: {other:?}"),
    }
}

#[test]
fn a_check_box_with_no_verb_is_clickable_by_pointer_on_x11() {
    let bare = node(
        CHECK_BOX,
        &[SENSITIVE, FOCUSABLE],
        &[COMPONENT_INTERFACE],
        &[],
    );
    assert_eq!(tokens(&bare, &x11()), ["SetFocus", "Click"]);
}

#[test]
fn only_a_bare_enabled_check_box_with_a_component_on_a_pointer_session_takes_the_token() {
    let enabled = [SENSITIVE, FOCUSABLE];
    let wayland = SessionCapabilities::for_test(DesktopTransport::Wayland("/run/w".into()), None);
    let bus_only =
        SessionCapabilities::for_test(DesktopTransport::BusOnly(DisplayCause::NotConfigured), None);
    let bare = node(CHECK_BOX, &enabled, &[COMPONENT_INTERFACE], &[]);
    for session in [&wayland, &bus_only] {
        assert!(!tokens(&bare, session).contains(&"Click".to_owned()));
    }
    let no_component = node(CHECK_BOX, &enabled, &[], &[]);
    assert!(!tokens(&no_component, &x11()).contains(&"Click".to_owned()));
    for other in [PUSH_BUTTON, RADIO_BUTTON] {
        let node = node(other, &enabled, &[COMPONENT_INTERFACE], &[]);
        assert!(
            !tokens(&node, &x11()).contains(&"Click".to_owned()),
            "{other}"
        );
    }
}
