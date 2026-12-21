use agent_desktop_core::{DeliverySemantics, ErrorCode, WindowOp};

use super::ensure_window_capability;
use crate::system::x11::control::AllowedActions;

const READINGS: [Option<bool>; 3] = [None, Some(false), Some(true)];

fn operations() -> [WindowOp; 5] {
    [
        WindowOp::Maximize,
        WindowOp::Minimize,
        WindowOp::Restore,
        WindowOp::Move { x: 1.0, y: 2.0 },
        WindowOp::Resize {
            width: 300.0,
            height: 200.0,
        },
    ]
}

#[test]
fn every_combination_refuses_only_what_the_manager_forbids() {
    for maximize in READINGS {
        for resize in READINGS {
            let allowed = AllowedActions { maximize, resize };
            for op in operations() {
                let forbidden = match op {
                    WindowOp::Maximize => maximize == Some(false),
                    WindowOp::Resize { .. } => resize == Some(false),
                    _ => false,
                };
                let answer = ensure_window_capability(allowed, &op);
                assert_eq!(answer.is_err(), forbidden, "{allowed:?} {op:?}");
                if let Err(error) = answer {
                    assert_eq!(error.code, ErrorCode::ActionNotSupported);
                    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
                }
            }
        }
    }
}
