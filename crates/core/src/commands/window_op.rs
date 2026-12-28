use crate::{
    AppError, InteractionPolicy, WindowOp,
    adapter::PlatformAdapter,
    commands::helpers::{AppArgs, window_op_command},
};
use serde_json::Value;

/// Runs a minimize, maximize or restore against the window the arguments
/// resolve to.
pub fn execute(
    args: AppArgs,
    op: WindowOp,
    adapter: &dyn PlatformAdapter,
    policy: InteractionPolicy,
) -> Result<Value, AppError> {
    window_op_command(args, adapter, op, policy)
}
