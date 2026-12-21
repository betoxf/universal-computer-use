use agent_desktop_core::{
    AppError, PermissionReport, PlatformAdapter,
    commands::{
        permissions as permissions_command, skills as skills_command, wait as wait_command,
    },
    context::CommandContext,
};
use serde_json::Value;

use crate::cli_args::{
    skills::{SkillsAction, SkillsArgs},
    system::{PermissionsArgs, WaitArgs},
};

pub(super) fn wait(
    args: WaitArgs,
    adapter: &dyn PlatformAdapter,
    context: &CommandContext,
) -> Result<Value, AppError> {
    wait_command::execute(args.to_core()?, adapter, context)
}

pub(super) fn permissions(
    args: PermissionsArgs,
    adapter: &dyn PlatformAdapter,
    permission_report: &PermissionReport,
) -> Result<Value, AppError> {
    permissions_command::execute_with_report(
        permissions_command::PermissionsArgs {
            request: args.request,
            guide: args.guide,
        },
        adapter,
        permission_report,
    )
}

pub(super) fn skills(args: SkillsArgs) -> Result<Value, AppError> {
    match args.action.unwrap_or(SkillsAction::List) {
        SkillsAction::List => skills_command::list(),
        SkillsAction::Path => skills_command::path(),
        SkillsAction::Get(get) => skills_command::get(skills_command::GetArgs {
            name: get.name,
            full: get.full,
            reference: get.reference,
        }),
    }
}
