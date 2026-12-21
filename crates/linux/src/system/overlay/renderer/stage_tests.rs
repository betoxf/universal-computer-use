use agent_desktop_core::Rect;

use super::*;

fn rect(height: f64) -> Rect {
    Rect {
        x: 0.0,
        y: 0.0,
        width: 2.0,
        height,
    }
}

#[test]
fn a_caret_is_as_tall_as_its_line_within_bounds() {
    assert_eq!(caret_height(&rect(18.0)), 18);
    assert_eq!(caret_height(&rect(0.0)), 4);
    assert_eq!(caret_height(&rect(5000.0)), 512);
}

#[test]
fn a_window_owner_names_its_session_and_agent_as_stacking_reads_them() {
    let key = ("s1".to_owned(), Some("agent-a".to_owned()));
    let parsed: (String, Option<String>) = serde_json::from_slice(&owner(&key).unwrap()).unwrap();
    assert_eq!(parsed, key);
}

fn overlay_windows(display: &str) -> usize {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};

    use crate::system::overlay::cursor_overlay::replied;

    let (connection, index) = connect(display).unwrap();
    let root = connection.setup().roots[index].root;
    let atom = replied(connection.intern_atom(false, b"_AGENT_DESKTOP_CURSOR_OWNER"))
        .unwrap()
        .atom;
    replied(connection.query_tree(root))
        .unwrap()
        .children
        .into_iter()
        .filter(|window| {
            connection
                .get_property(false, *window, atom, AtomEnum::STRING, 0, 64)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .is_some_and(|property| !property.value.is_empty())
        })
        .count()
}

fn settled_at(display: &str, expected: usize) -> bool {
    (0..40).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(50));
        overlay_windows(display) == expected
    })
}

#[test]
#[ignore = "needs a private X11 session; run with --ignored inside scripts/linux-session.sh"]
fn a_stage_leaves_no_overlay_window_when_removed_or_dropped() {
    let display = std::env::var("DISPLAY").unwrap();
    let before = overlay_windows(&display);
    let enable = CursorOverlayControl::enable("stage-test".into(), Default::default());
    let mut stage = Stage::open(&display).unwrap();
    stage.apply(&enable).unwrap();
    assert_eq!(overlay_windows(&display), before + 1);
    stage.remove(None).unwrap();
    assert!(settled_at(&display, before), "remove left a window");
    stage.apply(&enable).unwrap();
    assert_eq!(overlay_windows(&display), before + 1);
    drop(stage);
    assert!(settled_at(&display, before), "drop left a window");
}
