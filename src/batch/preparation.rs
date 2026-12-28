use agent_desktop_core::{
    AdapterError, AppError, DeliverySemantics, ErrorCode, PermissionReport, PermissionScope,
    commands::batch::BatchCommand, context::CommandContext,
};
use serde_json::{Value, json};

use crate::cli::Commands;

pub(crate) const MAX_BATCH_JSON_BYTES: usize = 1024 * 1024;
pub(super) const MAX_BATCH_ENTRIES: usize = 64;

pub(super) struct PreparedCommand {
    pub name: String,
    pub command: Commands,
    pub context: CommandContext,
}

type ParsedEntry = (usize, String, Commands, Option<String>);

/// Every batch entry, decoded and validated once. The permission scope, the
/// per-entry preflight, and the run all read this same list.
#[derive(Debug)]
pub(crate) struct ParsedBatch {
    entries: Vec<ParsedEntry>,
}

impl ParsedBatch {
    pub(crate) fn permission_scope(&self) -> PermissionScope {
        self.entries
            .iter()
            .fold(PermissionScope::NONE, |scope, (_, _, command, _)| {
                scope.union(crate::command_policy::permission_scope(command))
            })
    }

    pub(super) fn prepare(
        self,
        permission_report: &PermissionReport,
        context: &CommandContext,
    ) -> Result<Vec<PreparedCommand>, AppError> {
        for (index, name, command, _) in &self.entries {
            crate::command_policy::preflight(command, permission_report)
                .map_err(|error| located_error(*index, name, error))?;
        }
        self.entries
            .into_iter()
            .map(|(index, name, command, session)| {
                let item_context = context
                    .for_batch_item(session)
                    .map_err(|error| located_error(index, &name, error))?;
                crate::command_policy::preflight_context(&command, &item_context)
                    .map_err(|error| located_error(index, &name, error))?;
                Ok(PreparedCommand {
                    name,
                    command,
                    context: item_context,
                })
            })
            .collect()
    }
}

pub(crate) fn validate_entries(input: &str) -> Result<(), AppError> {
    parse_and_validate(input).map(|_| ())
}

/// Prepares every entry from JSON in one step, for tests that pin how one bad
/// entry refuses the whole batch before anything runs.
#[cfg(test)]
pub(super) fn prepare(
    input: &str,
    permission_report: &PermissionReport,
    context: &CommandContext,
) -> Result<Vec<PreparedCommand>, AppError> {
    parse_and_validate(input)?.prepare(permission_report, context)
}

/// The batch input limit. The stdin route applies it to the bytes it read
/// before decoding them, so an oversized document reports its size instead of
/// a UTF-8 error from a character the read cut in half.
pub(crate) fn check_json_size(len: usize) -> Result<(), AppError> {
    if len > MAX_BATCH_JSON_BYTES {
        return Err(limit_error(
            "Batch JSON exceeds the input limit",
            json!({ "actual_bytes": len, "max_bytes": MAX_BATCH_JSON_BYTES }),
        ));
    }
    Ok(())
}

/// Parses every entry and rejects malformed input before any platform state
/// or permission report is read.
pub(crate) fn parse_and_validate(input: &str) -> Result<ParsedBatch, AppError> {
    check_json_size(input.len())?;
    let items = agent_desktop_core::commands::batch::parse_commands(input)?;
    if items.len() > MAX_BATCH_ENTRIES {
        return Err(limit_error(
            "Batch contains too many entries",
            json!({ "actual_entries": items.len(), "max_entries": MAX_BATCH_ENTRIES }),
        ));
    }
    let mut entries = Vec::with_capacity(items.len());
    for (index, item) in items.into_iter().enumerate() {
        entries.push(parse_entry(index, item)?);
    }
    Ok(ParsedBatch { entries })
}

fn parse_entry(index: usize, item: BatchCommand) -> Result<ParsedEntry, AppError> {
    let name = item.command.clone();
    let session = item.session.clone();
    if let Some(session) = session.as_deref() {
        agent_desktop_core::context::validate_session_id(session)
            .map_err(|error| located_error(index, &name, error))?;
    }
    let command = super::parse_command(item).map_err(|error| located_error(index, &name, error))?;
    crate::command_policy::validate_args(&command)
        .map_err(|error| located_error(index, &name, error))?;
    Ok((index, name, command, session))
}

fn located_error(index: usize, command: &str, error: AppError) -> AppError {
    match error {
        AppError::Adapter(mut source) => {
            let cause_details = source.details.take();
            let mut details = json!({ "batch_index": index, "batch_command": command });
            if let Some(cause_details) = cause_details {
                details["cause_details"] = cause_details;
            }
            source.message = format!(
                "Batch entry {index} ('{command}') failed validation: {}",
                source.message
            );
            source.details = Some(details);
            source.disposition = DeliverySemantics::not_delivered();
            source.into()
        }
        other => AdapterError::new(ErrorCode::Internal, other.to_string())
            .with_details(json!({ "batch_index": index, "batch_command": command }))
            .with_disposition(DeliverySemantics::not_delivered())
            .into(),
    }
}

fn limit_error(message: &str, details: Value) -> AppError {
    AdapterError::new(ErrorCode::InvalidArgs, message)
        .with_suggestion("Split the batch or narrow commands that return large payloads")
        .with_details(details)
        .with_disposition(DeliverySemantics::not_delivered())
        .into()
}
