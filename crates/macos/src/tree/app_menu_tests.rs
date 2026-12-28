use super::*;
use crate::tree::surface_search::surface_limit_error;
use agent_desktop_core::Deadline;

#[test]
fn only_complete_menu_root_absence_gets_a_typed_surface_error() {
    for (surface, message) in [
        (SnapshotSurface::Menu, "No open menu"),
        (SnapshotSurface::Menu, "No open context menu"),
        (SnapshotSurface::Menubar, "No menu bar found"),
    ] {
        let error = require_root::<u8>(Ok(None), surface, message).unwrap_err();
        assert_eq!(error.code, ErrorCode::ElementNotFound);
        assert_eq!(error.message, message);
        assert_eq!(
            error.suggestion.as_deref(),
            Some(if surface == SnapshotSurface::Menu {
                "Open the menu, then take a fresh snapshot with --surface menu"
            } else {
                "Ensure the application exposes the menubar surface, then take a fresh snapshot with --surface menubar"
            })
        );
        assert_eq!(
            error.details.unwrap(),
            serde_json::json!({
                "kind": "surface_absent",
                "complete": true,
                "surface": surface.as_str(),
            })
        );
        assert_eq!(require_root(Ok(Some(7)), surface, message).unwrap(), 7);
        let invalidated = AdapterError::new(ErrorCode::AppUnresponsive, "invalidated root")
            .with_details(serde_json::json!({
                "ax_error": accessibility_sys::kAXErrorInvalidUIElement,
                "complete": false,
            }));
        let error = require_root::<u8>(Err(invalidated), surface, message).unwrap_err();
        assert_eq!(error.code, ErrorCode::AppUnresponsive);
        assert_eq!(error.message, "invalidated root");
        assert_eq!(
            error.details.unwrap(),
            serde_json::json!({
                "ax_error": accessibility_sys::kAXErrorInvalidUIElement,
                "complete": false,
            })
        );
    }
}

fn current_identity() -> crate::system::process::process_identity::ProcessIdentity {
    crate::system::process::process_identity::ProcessIdentity::capture(
        i32::try_from(std::process::id()).unwrap(),
    )
    .unwrap()
    .unwrap()
}

#[test]
fn menu_observation_retries_native_transience_but_not_deterministic_incompleteness() {
    let mut reads = 0;
    let result = observe(current_identity(), Deadline::after(1000).unwrap(), || {
        reads += 1;
        if reads == 1 {
            Err(surface_read::map_error(
                "AXRole",
                accessibility_sys::kAXErrorCannotComplete,
            ))
        } else {
            Ok("fresh menu")
        }
    });
    assert_eq!(result.unwrap(), "fresh menu");
    assert_eq!(reads, 2);
    let mut reads = 0;
    let error = observe(current_identity(), Deadline::after(1000).unwrap(), || {
        reads += 1;
        match reads {
            1 | 3 => Err(surface_read::map_error(
                "AXRole",
                accessibility_sys::kAXErrorInvalidUIElement,
            )),
            2 => Err(surface_read::map_error(
                "AXRole",
                accessibility_sys::kAXErrorCannotComplete,
            )),
            _ => Ok("must not reacquire again"),
        }
    })
    .unwrap_err();
    assert_eq!(reads, 3);
    assert!(!error.permits_retry_by_default());
    assert_eq!(error.details.unwrap()["menu_root_reacquired"], true);
    for expected in [surface_limit_error(), invalid_root_error()] {
        let mut attempts = 0;
        let error = observe::<()>(current_identity(), Deadline::after(1000).unwrap(), || {
            attempts += 1;
            assert_eq!(attempts, 1);
            Err(expected.clone())
        })
        .unwrap_err();
        assert_eq!(error.details, expected.details);
        assert!(!error.permits_retry_by_default());
    }
    let error = observe::<()>(current_identity(), Deadline::after(0).unwrap(), || {
        panic!("expired observation must not read a menu")
    })
    .unwrap_err();
    assert_eq!(error.code, ErrorCode::Timeout);
}

#[test]
fn terminal_menu_errors_are_not_retried() {
    for (code, details) in [
        (
            ErrorCode::PermDenied,
            serde_json::json!({ "complete": false }),
        ),
        (
            ErrorCode::StaleRef,
            serde_json::json!({ "complete": false }),
        ),
        (
            ErrorCode::AmbiguousTarget,
            serde_json::json!({ "complete": true }),
        ),
        (
            ErrorCode::ElementNotFound,
            serde_json::json!({ "complete": true }),
        ),
        (
            ErrorCode::AppUnresponsive,
            serde_json::json!({ "complete": false, "retryable": false }),
        ),
    ] {
        let mut reads = 0;
        let error = observe::<()>(current_identity(), Deadline::after(1000).unwrap(), || {
            reads += 1;
            assert_eq!(reads, 1);
            Err(AdapterError::new(code.clone(), "terminal").with_details(details.clone()))
        })
        .unwrap_err();
        assert_eq!(error.code, code);
        assert_eq!(reads, 1);
    }
}

#[test]
fn process_exit_rejects_menu_reads_before_and_after_observation() {
    for phase in ["before", "success", "incomplete", "absent"] {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let identity = crate::system::process::process_identity::ProcessIdentity::capture(
            i32::try_from(child.id()).unwrap(),
        )
        .unwrap()
        .unwrap();
        if phase == "before" {
            child.kill().unwrap();
            child.wait().unwrap();
        }
        let mut reads = 0;
        let error = observe(identity, Deadline::after(1000).unwrap(), || {
            reads += 1;
            assert_ne!(phase, "before");
            child.kill().unwrap();
            child.wait().unwrap();
            if phase == "incomplete" {
                Err(surface_limit_error())
            } else if phase == "absent" {
                require_root(Ok(None), SnapshotSurface::Menu, "No open menu")
            } else {
                Ok("read from exited process")
            }
        })
        .unwrap_err();
        assert_eq!(error.code, ErrorCode::StaleRef);
        assert_eq!(reads, usize::from(phase != "before"));
    }
}

#[test]
fn open_menu_ids_follow_unfiltered_menubar_provenance() {
    let discover = |selected: &[u8]| {
        let items = vec![
            ("app/menubar/children/0".into(), 10),
            ("app/menubar/children/1".into(), 20),
            ("app/menubar/children/2".into(), 30),
        ];
        open_menubar_menus_with(
            items,
            &mut |node| {
                Ok(match node {
                    10 => vec![11, 12],
                    20 => vec![21, 22],
                    30 => vec![31, 32],
                    _ => vec![],
                })
            },
            &mut |node| Ok(selected.contains(node)),
            &mut |node| Ok(node % 10 == 2),
        )
        .unwrap()
    };
    let file = discover(&[10]);
    let edit = discover(&[20]);
    let both = discover(&[10, 20]);
    assert_eq!(file, [("app/menubar/children/0/children/1".into(), 12)]);
    assert_eq!(edit, [("app/menubar/children/1/children/1".into(), 22)]);
    assert_eq!(both, [file[0].clone(), edit[0].clone()]);
}

#[test]
fn incomplete_selected_menu_children_cannot_produce_an_empty_or_partial_inventory() {
    let items = vec![
        ("app/menubar/children/0".into(), 1_u8),
        ("app/menubar/children/1".into(), 2_u8),
    ];
    let error = open_menubar_menus_with(
        items,
        &mut |node| match node {
            1 => Ok(vec![3]),
            _ => Err(surface_limit_error()),
        },
        &mut |_| Ok(true),
        &mut |_| Ok(true),
    )
    .unwrap_err();
    assert_eq!(error.details.unwrap()["complete"], false);
}

const DIRECT_MENU: &str = "app/extras-menubar/children/0/children/0";
const GROUPED_MENU: &str = "app/extras-menubar/children/0/children/0/children/0";

fn extras_menus(
    node: impl FnMut(&u8) -> Result<MenuBarNode, AdapterError>,
    selected: &'static [u8],
    is_menu: impl FnMut(&u8) -> Result<bool, AdapterError>,
) -> Vec<(String, u8)> {
    let (mut node, mut is_menu) = (node, is_menu);
    let mut selected = |value: &u8| Ok(selected.contains(value));
    let mut children = children_of;
    let items = status_items_with(&0, "app/extras-menubar", &mut children, &mut node).unwrap();
    open_menubar_menus_with(items, &mut children, &mut selected, &mut is_menu).unwrap()
}

fn children_of(value: &u8) -> Result<Vec<u8>, AdapterError> {
    Ok(match value {
        0 => vec![1],
        1 => vec![2],
        2 => vec![3],
        _ => vec![],
    })
}

fn items_among(
    items: &'static [u8],
    wrappers: &'static [u8],
) -> impl FnMut(&u8) -> Result<MenuBarNode, AdapterError> {
    move |value| {
        Ok(if items.contains(value) {
            MenuBarNode::Item
        } else if wrappers.contains(value) {
            MenuBarNode::Wrapper
        } else {
            MenuBarNode::Other
        })
    }
}

fn bounds(width: f64) -> agent_desktop_core::Rect {
    agent_desktop_core::Rect {
        x: 401.0,
        y: 187.0,
        width,
        height: 200.0,
    }
}

#[test]
fn a_selected_extras_status_item_reports_its_open_menu() {
    let hidden = bounds(300.0);
    let direct = extras_menus(items_among(&[1], &[]), &[1], |v| Ok(*v == 2));
    let grouped = extras_menus(items_among(&[2], &[1]), &[2], |v| Ok(*v == 3));
    let closed = extras_menus(items_among(&[1], &[]), &[], |v| Ok(*v == 2));
    let invisible = extras_menus(items_among(&[1], &[]), &[1], |_| {
        Ok(menu_visible(None, Some(true), Some(hidden)))
    });

    assert_eq!(direct, [(DIRECT_MENU.into(), 2)]);
    assert_eq!(grouped, [(GROUPED_MENU.into(), 3)]);
    assert!(closed.is_empty());
    assert!(invisible.is_empty());
}

#[test]
fn extras_bar_node_accepts_both_status_item_roles_and_grouping_wrappers() {
    for role in ["AXMenuBarItem", "AXMenuItem"] {
        assert_eq!(extras_bar_node(Some(role)), MenuBarNode::Item);
    }
    for role in ["AXGroup", "AXGenericElement", "AXSplitGroup"] {
        assert_eq!(extras_bar_node(Some(role)), MenuBarNode::Wrapper);
    }
    assert_eq!(extras_bar_node(Some("AXButton")), MenuBarNode::Other);
    assert_eq!(extras_bar_node(None), MenuBarNode::Other);
}

#[test]
fn a_menu_needs_visible_bounds_to_count_as_open() {
    let open = bounds(300.0);
    let empty = bounds(0.0);

    assert!(menu_visible(None, Some(false), Some(open)));
    assert!(!menu_visible(Some(false), Some(false), Some(open)));
    assert!(!menu_visible(None, Some(true), Some(open)));
    assert!(!menu_visible(None, None, None));
    assert!(!menu_visible(Some(true), Some(false), Some(empty)));
}
