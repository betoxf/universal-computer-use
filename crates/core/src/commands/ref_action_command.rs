//! The one entry point for ref-qualified actions. `DoubleClick` tries the
//! platform's open action first and fails closed unless a headed policy allows
//! the physical fallback.

use crate::{
    AppError,
    actions::action::Action,
    adapter::PlatformAdapter,
    commands::helpers::{RefArgs, execute_ref_action_with_context},
    context::CommandContext,
};
use serde_json::Value;

/// Runs `action` against the element `args.ref_id` names, through the shared
/// resolution, policy and postcondition pipeline.
pub fn execute(
    args: RefArgs,
    action: Action,
    adapter: &dyn PlatformAdapter,
    context: &CommandContext,
) -> Result<Value, AppError> {
    execute_ref_action_with_context(args, adapter, context.request_base(action), context)
}

#[cfg(test)]
#[path = "ref_action_command_tests.rs"]
mod tests;
