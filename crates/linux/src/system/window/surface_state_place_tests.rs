use super::tests::place_windows;
use super::*;
use crate::system::process::process_facts::ProcessFacts;
use crate::system::registry::registry_app::assemble;
use crate::system::window::window_listing::collect;
use crate::tree::properties::toolkit_id::ToolkitId;
use crate::tree::test_support::helpers::{read_of, words, x11_client};
use crate::tree::{AtspiElement, Field};
use agent_desktop_core::Rect;

fn twin_windows(active: &[bool]) -> Vec<ListedWindow> {
    let app = assemble(
        AtspiElement::new(":1.9", "/org/a11y/atspi/accessible/root", 321),
        ProcessFacts {
            executable: None,
            comm: "x".to_owned(),
            exe_basename: Some("x".to_owned()),
            instance: "boot:42".to_owned(),
        },
        Some(Some("App".to_owned())),
        ToolkitId {
            name: Some("gtk".to_owned()),
            version: Some("4.14.5".to_owned()),
            ..Default::default()
        },
    );
    let nodes = active
        .iter()
        .enumerate()
        .map(|(index, active)| {
            let mut node = read_of(23, "Doc", &[]).node;
            node.element = AtspiElement::new(":1.9", format!("/frame/{index}"), 321);
            node.traits.interfaces =
                Field::Present(vec![crate::tree::COMPONENT_INTERFACE.to_owned()]);
            node.traits.states = Field::Present(words(if *active { &[25, 1] } else { &[25] }));
            node.extents = Field::Present(Extents {
                x: 0,
                y: 0,
                width: 10,
                height: 10,
            });
            node
        })
        .collect();
    collect(&[(0, &app)], &[nodes])
}

fn windows(toolkit: (&str, &str)) -> Vec<ListedWindow> {
    let app = assemble(
        AtspiElement::new(":1.9", "/org/a11y/atspi/accessible/root", 321),
        ProcessFacts {
            executable: None,
            comm: "x".to_owned(),
            exe_basename: Some("x".to_owned()),
            instance: "boot:42".to_owned(),
        },
        Some(Some("App".to_owned())),
        ToolkitId {
            name: Some(toolkit.0.to_owned()),
            version: Some(toolkit.1.to_owned()),
            ..Default::default()
        },
    );
    let mut node = read_of(23, "Doc", &[]).node;
    node.element = AtspiElement::new(":1.9", "/org/a11y/atspi/accessible/1", 321);
    node.traits.interfaces = Field::Present(vec![crate::tree::COMPONENT_INTERFACE.to_owned()]);
    node.traits.states = Field::Present(words(&[25, 1]));
    collect(&[(0, &app)], &[vec![node]])
}

fn client(id: u32, x: i32, y: i32) -> X11Client {
    X11Client {
        pid: Some(321),
        title: "Doc".into(),
        bounds: Some(Extents {
            x,
            y,
            width: 10,
            height: 10,
        }),
        ..x11_client(id)
    }
}

fn ready(clients: Vec<X11Client>) -> X11Read<ClientList> {
    X11Read::Ready(ClientList {
        active: None,
        clients,
    })
}

#[test]
fn a_window_without_global_position_takes_the_origin_of_its_unique_client() {
    let mut listed = windows(("gtk", "4.14.5"));
    assert_eq!(listed[0].info.bounds, None);
    place_windows(&mut listed, &ready(vec![client(7, 460, 165)]), None);
    let bounds = listed[0].info.bounds.expect("a position");
    assert_eq!((bounds.x, bounds.y), (460.0, 165.0));
    assert_eq!((bounds.width, bounds.height), (10.0, 10.0));
}

#[test]
fn a_window_that_maps_to_two_clients_has_no_position() {
    let mut listed = windows(("gtk", "4.14.5"));
    place_windows(
        &mut listed,
        &ready(vec![client(7, 460, 165), client(8, 20, 20)]),
        None,
    );
    assert_eq!(listed[0].info.bounds, None);
}

#[test]
fn a_window_has_no_position_when_the_display_server_did_not_answer() {
    for state in [X11Read::Unavailable, X11Read::NoManager] {
        let mut listed = windows(("gtk", "4.14.5"));
        place_windows(&mut listed, &state, None);
        assert_eq!(listed[0].info.bounds, None);
    }
}

#[test]
fn an_unreadable_toolkit_is_treated_as_having_no_global_position() {
    let mut listed = windows(("clutter", "1.0"));
    place_windows(&mut listed, &ready(vec![client(7, 300, 90)]), None);
    assert_eq!(listed[0].info.bounds.map(|rect| rect.x), Some(300.0));
}

#[test]
fn a_global_position_toolkit_is_reported_as_the_client_that_draws_it() {
    let mut listed = windows(("gtk", "3.24.41"));
    assert!(listed[0].info.bounds.is_some());
    place_windows(&mut listed, &ready(vec![client(7, 460, 165)]), None);
    assert_eq!(
        listed[0].info.bounds,
        Some(Rect {
            x: 460.0,
            y: 165.0,
            width: 10.0,
            height: 10.0
        })
    );
}

#[test]
fn a_global_position_toolkit_with_no_client_keeps_the_extents_it_reported() {
    let mut listed = windows(("gtk", "3.24.41"));
    let reported = listed[0].info.bounds;
    assert!(reported.is_some());
    place_windows(&mut listed, &ready(vec![]), None);
    assert_eq!(listed[0].info.bounds, reported);
}

#[test]
fn a_hidden_client_marks_its_window_minimized_and_not_visible() {
    let mut listed = windows(("gtk", "4.14.5"));
    assert_eq!(listed[0].info.state.minimized, Some(false));
    let mut hidden = client(7, 460, 165);
    hidden.hidden = true;
    place_windows(&mut listed, &ready(vec![hidden]), None);
    assert_eq!(listed[0].info.state.minimized, Some(true));
    assert_eq!(listed[0].info.state.visible, Some(false));
}

#[test]
fn a_shown_client_or_a_silent_display_server_leaves_the_toolkit_state() {
    for state in [
        ready(vec![client(7, 460, 165)]),
        X11Read::Unavailable,
        X11Read::NoManager,
    ] {
        let mut listed = windows(("gtk", "4.14.5"));
        place_windows(&mut listed, &state, None);
        assert_eq!(listed[0].info.state.minimized, Some(false));
        assert_eq!(listed[0].info.state.visible, Some(true));
    }
}

#[test]
fn a_window_that_maps_to_two_clients_is_not_marked_minimized() {
    let mut listed = windows(("gtk", "4.14.5"));
    let mut hidden = client(7, 460, 165);
    hidden.hidden = true;
    place_windows(&mut listed, &ready(vec![hidden, client(8, 20, 20)]), None);
    assert_eq!(listed[0].info.state.minimized, Some(false));
}

#[test]
fn a_gtk_window_with_a_client_side_shadow_is_placed_inside_the_shadow() {
    let mut shadowed = client(7, 37, 64);
    shadowed.shadow = (61, 55, 0, 0);
    let mut listed = windows(("gtk", "4.14.5"));

    place_windows(&mut listed, &ready(vec![shadowed]), None);

    let bounds = listed[0].info.bounds.expect("a position");
    assert_eq!((bounds.x, bounds.y), (98.0, 119.0));
}

#[test]
fn a_gtk_window_with_a_shadow_has_the_size_of_its_client_less_the_shadow() {
    let mut shadowed = client(7, 37, 79);
    shadowed.shadow = (61, 55, 61, 67);
    shadowed.bounds = Some(Extents {
        x: 37,
        y: 79,
        width: 542,
        height: 682,
    });
    let mut listed = windows(("gtk", "4.14.5"));
    listed[0].frame.extents = Some(Extents {
        x: 0,
        y: 0,
        width: 360,
        height: 460,
    });

    place_windows(&mut listed, &ready(vec![shadowed]), None);

    let bounds = listed[0].info.bounds.expect("a position");
    assert_eq!(
        (bounds.x, bounds.y, bounds.width, bounds.height),
        (98.0, 134.0, 420.0, 560.0)
    );
}

#[test]
fn a_window_without_a_shadow_has_the_size_of_its_client_not_the_stale_extents() {
    let mut maximized = client(7, 66, 32);
    maximized.bounds = Some(Extents {
        x: 66,
        y: 32,
        width: 1214,
        height: 768,
    });
    let mut listed = windows(("gtk", "4.14.5"));
    listed[0].frame.extents = Some(Extents {
        x: 0,
        y: 0,
        width: 700,
        height: 520,
    });

    place_windows(&mut listed, &ready(vec![maximized]), None);

    let bounds = listed[0].info.bounds.expect("a position");
    assert_eq!(
        (bounds.x, bounds.y, bounds.width, bounds.height),
        (66.0, 32.0, 1214.0, 768.0)
    );
}

#[test]
fn tied_clients_that_all_report_hidden_mark_each_same_titled_window_minimized() {
    let mut listed = twin_windows(&[false, false]);
    let mut first = client(7, 460, 165);
    let mut second = client(8, 20, 20);
    first.hidden = true;
    second.hidden = true;
    place_windows(&mut listed, &ready(vec![first, second]), None);
    for window in &listed {
        assert_eq!(window.info.state.minimized, Some(true));
        assert_eq!(window.info.state.visible, Some(false));
    }
}
