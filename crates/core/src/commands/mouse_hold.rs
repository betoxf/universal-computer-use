use crate::{AppError, Modifier, MouseButton, adapter::PlatformAdapter, context::CommandContext};
use serde_json::Value;

/// The pointer position, button and modifiers a held-input command was asked
/// for. They are parsed before the refusal, so a malformed call still reports
/// the argument error.
pub struct MouseHoldArgs {
    pub x: f64,
    pub y: f64,
    pub button: MouseButton,
    pub modifiers: Vec<Modifier>,
}

/// Which half of a pointer hold the caller asked for.
#[derive(Debug, Clone, Copy)]
pub enum MouseHold {
    Down,
    Up,
}

impl MouseHold {
    fn command(self) -> &'static str {
        match self {
            Self::Down => "mouse-down",
            Self::Up => "mouse-up",
        }
    }
}

/// Refuses a held pointer button. The stateless CLI owns no transaction that
/// can guarantee the release, so both halves point at the atomic commands.
pub fn execute(
    _args: MouseHoldArgs,
    hold: MouseHold,
    _adapter: &dyn PlatformAdapter,
    _context: &CommandContext,
) -> Result<Value, AppError> {
    Err(super::input_hold_policy::reject(
        hold.command(),
        "mouse-click or drag",
    ))
}

#[cfg(test)]
#[path = "mouse_hold_tests.rs"]
mod tests;
