use agent_desktop_core::commands::batch::BatchCommand;

use super::parse_command;
use crate::cli::Commands;

#[test]
fn parses_window_relative_mouse_click_entry() {
    let command = parse_command(BatchCommand {
        command: "mouse-click".into(),
        session: None,
        args: serde_json::json!({ "window_id": "w-4", "window_xy": "12,30", "button": "right" }),
    })
    .expect("window-relative mouse-click parses");

    match command {
        Commands::MouseClick(args) => {
            assert_eq!(args.window_id.as_deref(), Some("w-4"));
            assert_eq!(args.window_xy.as_deref(), Some("12,30"));
            assert!(args.xy.is_none());
        }
        other => panic!("unexpected command: {other:?}"),
    }
}
