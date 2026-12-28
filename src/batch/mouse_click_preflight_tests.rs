use agent_desktop_core::{CommandContext, PermissionReport};

use super::preparation::prepare;

#[test]
fn malformed_mouse_click_entry_refuses_the_whole_batch_before_any_entry_runs() {
    let error = prepare(
        r#"[{"command":"status","args":{}},{"command":"mouse-click","args":{"window_id":"w-4"}}]"#,
        &PermissionReport::default(),
        &CommandContext::default(),
    )
    .err()
    .expect("a mouse-click with window_id and no window_xy is refused at preparation");

    assert!(error.to_string().contains("Batch entry 1"));
}
