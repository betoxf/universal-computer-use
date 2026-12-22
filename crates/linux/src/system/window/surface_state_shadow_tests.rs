use super::tests::place_windows;
use super::*;
use crate::system::process::process_facts::ProcessFacts;
use crate::system::registry::registry_app::assemble;
use crate::system::window::native_correlation::NativeCorrelation;
use crate::system::window::window_listing::collect;
use crate::system::x11::protocol::Desktops;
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
            instance: "0123456789abcdef0123456789abcdef:42".to_owned(),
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
            instance: "0123456789abcdef0123456789abcdef:42".to_owned(),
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

fn gtk3_window_with_shadow(
    shadow: (i32, i32, i32, i32),
) -> (Vec<ListedWindow>, X11Read<ClientList>) {
    let mut listed = windows(("gtk", "3.24.41"));
    listed[0].frame.global_position = true;
    listed[0].frame.extents = Some(Extents {
        x: 206,
        y: 72,
        width: 866,
        height: 629,
    });
    listed[0].info.bounds = Some(Rect {
        x: 206.0,
        y: 72.0,
        width: 866.0,
        height: 629.0,
    });
    let mut shadowed = client(7, 206, 72);
    shadowed.shadow = shadow;
    shadowed.bounds = Some(Extents {
        x: 206,
        y: 72,
        width: 866,
        height: 629,
    });
    (listed, ready(vec![shadowed]))
}

#[test]
fn a_gtk3_window_with_a_client_side_shadow_is_reported_without_the_shadow() {
    let (mut listed, state) = gtk3_window_with_shadow((26, 23, 26, 29));

    place_windows(&mut listed, &state, None);

    let bounds = listed[0].info.bounds.expect("bounds");
    assert_eq!(
        (bounds.x, bounds.y, bounds.width, bounds.height),
        (232.0, 95.0, 814.0, 577.0)
    );
}

#[test]
fn a_gtk3_window_without_a_shadow_keeps_its_bounds() {
    let (mut listed, state) = gtk3_window_with_shadow((0, 0, 0, 0));

    place_windows(&mut listed, &state, None);

    let bounds = listed[0].info.bounds.expect("bounds");
    assert_eq!(
        (bounds.x, bounds.y, bounds.width, bounds.height),
        (206.0, 72.0, 866.0, 629.0)
    );
}

fn tied_gtk3_windows(first: (i32, i32, i32, i32), second: (i32, i32, i32, i32)) -> Vec<Rect> {
    let (mut listed, _) = gtk3_window_with_shadow(first);
    listed.push(listed[0].clone());
    let twin = |id: u32, shadow| X11Client {
        shadow,
        ..client(id, 206, 72)
    };
    let state = ready(vec![twin(7, first), twin(8, second)]);

    place_windows(&mut listed, &state, None);

    let X11Read::Ready(list) = &state else {
        unreachable!("the state is ready")
    };
    assert_eq!(
        crate::system::window::native_correlation::classify(&listed, list)[0],
        NativeCorrelation::Ambiguous(vec![7, 8])
    );
    listed
        .iter()
        .filter_map(|window| window.info.bounds)
        .collect()
}

#[test]
fn tied_windows_whose_clients_share_a_shadow_lose_it_like_a_single_window() {
    let shadow = (26, 23, 26, 29);
    for bounds in tied_gtk3_windows(shadow, shadow) {
        assert_eq!(
            (bounds.x, bounds.y, bounds.width, bounds.height),
            (232.0, 95.0, 814.0, 577.0)
        );
    }
}

#[test]
fn tied_windows_whose_clients_differ_in_shadow_keep_the_rectangle_they_reported() {
    for bounds in tied_gtk3_windows((26, 23, 26, 29), (0, 0, 0, 0)) {
        assert_eq!(
            (bounds.x, bounds.y, bounds.width, bounds.height),
            (206.0, 72.0, 866.0, 629.0)
        );
    }
}

fn on_desktop(current: u32, window_on: u32) -> Desktops {
    use crate::system::x11::protocol::DesktopPlacement;
    Desktops {
        current: Some(current),
        placements: vec![(7, DesktopPlacement::On(window_on))],
    }
}

#[test]
fn a_window_on_another_desktop_is_not_visible() {
    let mut listed = windows(("gtk", "3.24.41"));
    assert_eq!(listed[0].info.state.visible, Some(true));
    place_windows(
        &mut listed,
        &ready(vec![client(7, 0, 0)]),
        Some(&on_desktop(0, 1)),
    );
    assert_eq!(listed[0].info.state.visible, Some(false));
}

#[test]
fn a_window_on_the_current_desktop_or_with_no_desktop_evidence_keeps_what_the_toolkit_said() {
    let mut listed = windows(("gtk", "3.24.41"));
    let state = ready(vec![client(7, 0, 0)]);
    place_windows(&mut listed, &state, Some(&on_desktop(1, 1)));
    assert_eq!(listed[0].info.state.visible, Some(true));
    place_windows(&mut listed, &state, None);
    assert_eq!(listed[0].info.state.visible, Some(true));
}

fn active_client(id: u32) -> X11Read<ClientList> {
    X11Read::Ready(ClientList {
        active: Some(id),
        clients: vec![client(7, 460, 165), client(8, 20, 20)],
    })
}

fn origins(listed: &[ListedWindow]) -> Vec<Option<(f64, f64)>> {
    listed
        .iter()
        .map(|window| window.info.bounds.map(|bounds| (bounds.x, bounds.y)))
        .collect()
}

#[test]
fn two_same_titled_windows_are_placed_by_the_active_frame_and_the_active_client() {
    let mut listed = twin_windows(&[false, true]);
    place_windows(&mut listed, &active_client(8), None);
    assert_eq!(
        origins(&listed),
        vec![Some((460.0, 165.0)), Some((20.0, 20.0))]
    );
    let mut swapped = twin_windows(&[true, false]);
    place_windows(&mut swapped, &active_client(8), None);
    assert_eq!(
        origins(&swapped),
        vec![Some((20.0, 20.0)), Some((460.0, 165.0))]
    );
}

#[test]
fn same_titled_windows_nothing_separates_have_no_position() {
    let mut none_active = twin_windows(&[false, false]);
    place_windows(&mut none_active, &active_client(8), None);
    assert_eq!(origins(&none_active), vec![None, None]);
    let mut stranger = twin_windows(&[false, true]);
    place_windows(&mut stranger, &active_client(99), None);
    assert_eq!(origins(&stranger), vec![None, None]);
    let mut three = twin_windows(&[false, false, true]);
    place_windows(&mut three, &active_client(8), None);
    assert_eq!(origins(&three), vec![None, None, None]);
}

#[test]
fn a_decorated_window_is_reported_as_the_client_the_manager_moves_and_xwininfo_names() {
    use crate::system::x11::FrameExtents;
    use crate::system::x11::control::AllowedActions;
    use crate::system::x11::control::control_send::WindowWrite;
    use crate::system::x11::control::window_facts::WindowFacts;

    let mut listed = windows(("gtk", "3.24.41"));
    listed[0].frame.global_position = true;
    listed[0].frame.extents = Some(Extents {
        x: 212,
        y: 0,
        width: 600,
        height: 899,
    });
    let mut decorated = client(7, 212, 36);
    decorated.bounds = Some(Extents {
        x: 212,
        y: 36,
        width: 600,
        height: 863,
    });
    decorated.extents = Some(FrameExtents {
        left: 0,
        right: 0,
        top: 36,
        bottom: 0,
    });

    place_windows(&mut listed, &ready(vec![decorated]), None);

    let bounds = listed[0].info.bounds.expect("bounds");
    assert_eq!(
        (bounds.x, bounds.y, bounds.width, bounds.height),
        (212.0, 36.0, 600.0, 863.0)
    );
    let readback = WindowFacts {
        client: Extents {
            x: 212,
            y: 36,
            width: 600,
            height: 863,
        },
        hidden: false,
        maximized_vertical: false,
        maximized_horizontal: false,
        allowed: AllowedActions::default(),
    };
    let moved_to_the_listed_rectangle = WindowWrite::MoveResize {
        x: Some(bounds.x as i32),
        y: Some(bounds.y as i32),
        width: None,
        height: None,
    };
    assert!(crate::system::window::window_op_verdict::holds(
        &moved_to_the_listed_rectangle,
        &readback
    ));
}
