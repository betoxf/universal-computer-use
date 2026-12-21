//! The compact surface of `mcp --compact`: the served tools grouped into `desktop_observe` for the commands
//! that can change nothing, `desktop_act` for the rest, and `desktop_batch`, so a client with a tool limit
//! still reaches every command. The groups follow `command_policy`; no command is named here.

use serde_json::{Map, Value, json};

use super::catalog::Tool;
use crate::command_policy::{CommandAccess, command_access, has_mutating_variant};

pub(super) const OBSERVE_TOOL: &str = "desktop_observe";
const ACT_TOOL: &str = "desktop_act";
const BATCH_TOOL: &str = "desktop_batch";
const GROUP_TOOLS: [&str; 2] = [OBSERVE_TOOL, ACT_TOOL];

pub(crate) const INSTRUCTIONS: &str = "\
agent-desktop reads native accessibility trees and operates desktop apps through three tools: \
desktop_observe (commands that can only read), desktop_act (every command that changes something) \
and desktop_batch (several commands in order). desktop_observe always runs headless, even with \
server-level --headed. Pass `command`, such as \"snapshot\" or \"session \
start\", and that command's arguments either at the top level or inside `arguments`. Call \
desktop_observe with {\"command\": \"skills get\", \"name\": \"desktop\"} first for the observe-act \
loop, and with name \"platform\" for what differs on this OS. Refs such as @s8f3k2p9:e1 come from \
snapshot and go stale when the UI changes: on STALE_REF or AMBIGUOUS_TARGET, snapshot again. \
Repeat an action only when its disposition.retry is \"safe\".";

fn members<'a>(group: &'a str, tools: &'a [Tool]) -> impl Iterator<Item = &'a Tool> {
    let observes = group == OBSERVE_TOOL;
    let can_act = tools
        .iter()
        .any(|tool| command_access(&tool.path) == CommandAccess::Mutating);
    tools.iter().filter(move |tool| {
        tool.name != BATCH_TOOL
            && if observes {
                command_access(&tool.path) == CommandAccess::ReadOnly
            } else {
                can_act
                    && (command_access(&tool.path) == CommandAccess::Mutating
                        || has_mutating_variant(&tool.path))
            }
    })
}

fn label(tool: &Tool) -> String {
    tool.path.join(" ")
}

fn describes(tool: &Tool, command: &str) -> bool {
    let command = command.trim();
    [" ", "-", "_"]
        .iter()
        .any(|separator| tool.path.join(separator) == command)
        || tool.name == command
}

/// The `tools/list` entries: one per non-empty group, then `desktop_batch` when it is served.
pub(crate) fn definitions(tools: &[Tool]) -> Vec<Value> {
    let mut found = GROUP_TOOLS
        .iter()
        .filter_map(|group| group_definition(group, tools))
        .collect::<Vec<_>>();
    found.extend(
        tools
            .iter()
            .find(|tool| tool.name == BATCH_TOOL)
            .map(Tool::definition),
    );
    found
}

fn group_definition(group: &str, tools: &[Tool]) -> Option<Value> {
    let mut commands = Vec::new();
    let mut shared = Map::new();
    for tool in members(group, tools) {
        commands.push(label(tool));
        let definition = tool.definition();
        for (key, schema) in definition["inputSchema"]["properties"].as_object()? {
            shared
                .entry(key.clone())
                .and_modify(|existing| merge_property_schema(existing, schema))
                .or_insert_with(|| schema.clone());
        }
    }
    if commands.is_empty() {
        return None;
    }
    let mut properties = shared.clone();
    properties.insert(
        "command".into(),
        json!({ "type": "string", "enum": commands, "description": "The command to run" }),
    );
    properties.insert(
        "arguments".into(),
        json!({
            "type": "object",
            "description": "The command's arguments; they may also be top-level properties",
            "properties": shared,
            "additionalProperties": false,
        }),
    );
    let read_only = group == OBSERVE_TOOL;
    Some(json!({
        "name": group,
        "description": format!("agent-desktop commands: {}", commands.join(", ")),
        "annotations": { "readOnlyHint": read_only, "destructiveHint": !read_only, "openWorldHint": false },
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": ["command"],
            "additionalProperties": false,
        },
    }))
}

fn merge_property_schema(existing: &mut Value, incoming: &Value) {
    let variants = |schema: &Value| {
        schema
            .get("anyOf")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_else(|| vec![schema.clone()])
    };
    let mut merged = variants(existing);
    for candidate in variants(incoming) {
        if let Some(same) = merged.iter_mut().find(|schema| {
            schema.get("type") == candidate.get("type")
                && schema.get("items") == candidate.get("items")
                && (schema.get("enum") == candidate.get("enum")
                    || (schema["type"] == "string"
                        && (schema.get("enum").is_none() || candidate.get("enum").is_none())))
        }) {
            if same["type"] == "string"
                && (same.get("enum").is_none() || candidate.get("enum").is_none())
                && let Some(object) = same.as_object_mut()
            {
                object.remove("enum");
            }
        } else {
            merged.push(candidate);
        }
    }
    *existing = if merged.len() == 1 {
        merged.remove(0)
    } else {
        json!({ "anyOf": merged })
    };
}

type Resolved<'a> = (&'a Tool, Map<String, Value>);

/// The leaf tool a compact call runs and its merged arguments. `Ok(None)` means `name` is not a compact tool.
/// `desktop_observe` refuses a call that would change something, such as a screenshot with an output path.
pub(crate) fn resolve<'a>(
    name: &str,
    arguments: &Map<String, Value>,
    tools: &'a [Tool],
) -> Result<Option<Resolved<'a>>, String> {
    if name == BATCH_TOOL {
        return Ok(tools
            .iter()
            .find(|tool| tool.name == BATCH_TOOL)
            .map(|tool| (tool, arguments.clone())));
    }
    let Some(&group) = GROUP_TOOLS.iter().find(|group| **group == name) else {
        return Ok(None);
    };
    let command = arguments
        .get("command")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{name} requires a string 'command' argument"))?;
    let Some(tool) = members(group, tools).find(|tool| describes(tool, command)) else {
        let allowed = members(group, tools).map(label).collect::<Vec<_>>();
        return Err(format!(
            "Command '{command}' is not served by {name}. Commands: {}",
            allowed.join(", ")
        ));
    };
    let merged = merge(arguments)?;
    if group == OBSERVE_TOOL && tool.mutates(&merged) {
        let can_act = tools
            .iter()
            .any(|candidate| command_access(&candidate.path) == CommandAccess::Mutating);
        let hint = if can_act {
            format!("; use {ACT_TOOL}")
        } else {
            ", and this server is read-only".to_string()
        };
        return Err(format!(
            "{name} cannot run this call, because it would change something{hint}"
        ));
    }
    Ok(Some((tool, merged)))
}

fn merge(arguments: &Map<String, Value>) -> Result<Map<String, Value>, String> {
    let mut merged = match arguments.get("arguments") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(nested)) => nested.clone(),
        Some(_) => return Err("Argument 'arguments' must be an object".to_string()),
    };
    for (key, value) in arguments
        .iter()
        .filter(|(key, _)| !matches!(key.as_str(), "command" | "arguments"))
    {
        if merged.insert(key.clone(), value.clone()).is_some() {
            return Err(format!(
                "Argument '{key}' cannot be passed both at top level and inside 'arguments'"
            ));
        }
    }
    Ok(merged)
}

#[cfg(test)]
#[path = "compact_tests.rs"]
mod tests;
