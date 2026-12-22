use super::*;
use crate::mcp::catalog::{Admission, HeadedMode, admitted, tools};

fn names(definitions: &[Value]) -> Vec<&str> {
    definitions
        .iter()
        .filter_map(|definition| definition["name"].as_str())
        .collect()
}

fn command(name: &str) -> Map<String, Value> {
    Map::from_iter([("command".to_string(), Value::from(name))])
}

#[test]
fn every_tool_is_reachable_through_a_compact_tool() {
    let all = tools();
    let reachable = GROUP_TOOLS
        .iter()
        .map(|group| members(group, &all).count())
        .sum::<usize>();
    assert_eq!(
        reachable + 1,
        all.len() + 3,
        "three commands have mutating variants"
    );
    assert_eq!(
        names(&definitions(&all)),
        [OBSERVE_TOOL, ACT_TOOL, BATCH_TOOL]
    );
}

#[test]
fn a_read_only_server_has_only_the_observe_tool() {
    let tools = admitted(Admission {
        read_only: true,
        ..Default::default()
    });
    let definitions = definitions(&tools);
    assert_eq!(names(&definitions), [OBSERVE_TOOL]);
    assert_eq!(definitions[0]["annotations"]["readOnlyHint"], true);
}

#[test]
fn a_command_resolves_by_any_spelling_and_only_inside_its_group() {
    let tools = admitted(Admission {
        headed: HeadedMode::PerCall,
        ..Default::default()
    });
    let (tool, _) = resolve(ACT_TOOL, &command("session_start"), &tools)
        .expect("valid")
        .expect("served");
    assert_eq!(tool.path, ["session", "start"]);
    let error = resolve(OBSERVE_TOOL, &command("click"), &tools)
        .err()
        .expect("refused");
    assert!(error.contains("not served by desktop_observe"), "{error}");
    assert!(
        resolve("desktop_click", &command("click"), &tools)
            .expect("valid")
            .is_none()
    );
}

#[test]
fn the_observe_tool_refuses_a_call_that_would_change_something() {
    let tools = tools();
    let mut screenshot = command("screenshot");
    assert!(
        resolve(OBSERVE_TOOL, &screenshot, &tools)
            .expect("valid")
            .is_some()
    );
    screenshot.insert("output_path".into(), Value::from("/tmp/x.png"));
    let error = resolve(OBSERVE_TOOL, &screenshot, &tools)
        .err()
        .expect("refused");
    assert!(error.contains("use desktop_act"), "{error}");

    let read_only = admitted(Admission {
        read_only: true,
        ..Default::default()
    });
    let ro_error = resolve(OBSERVE_TOOL, &screenshot, &read_only)
        .err()
        .expect("refused");
    assert!(ro_error.contains("read-only"), "{ro_error}");
    assert!(!ro_error.contains("desktop_act"), "{ro_error}");
}

#[test]
fn mutating_variants_are_available_through_act() {
    let tools = admitted(Admission::default());
    for (name, key, value) in [
        ("screenshot", "output_path", json!("/tmp/x.png")),
        ("clipboard-get", "out", json!("/tmp/x.png")),
        ("permissions", "request", json!(true)),
        ("permissions", "guide", json!(true)),
    ] {
        let mut args = command(name);
        args.insert(key.into(), value);
        let (tool, merged) = resolve(ACT_TOOL, &args, &tools)
            .expect("valid")
            .expect("served");
        assert!(tool.mutates(&merged), "{name} {key}");
    }
}

#[test]
fn shared_schemas_preserve_types_and_unrestricted_strings() {
    let definitions = definitions(&admitted(Admission::default()));
    let observe = definitions
        .iter()
        .find(|d| d["name"] == OBSERVE_TOOL)
        .unwrap();
    let properties = &observe["inputSchema"]["properties"];
    let count = properties["count"]["anyOf"]
        .as_array()
        .expect("count union");
    assert!(count.iter().any(|schema| schema["type"] == "boolean"));
    assert!(count.iter().any(|schema| schema["type"] == "integer"));
    assert_eq!(properties["surface"]["type"], "string");
    assert!(properties["surface"].get("enum").is_none());
    assert_eq!(
        properties["arguments"]["properties"]["count"],
        properties["count"]
    );
    assert_eq!(
        properties["arguments"]["properties"]["surface"],
        properties["surface"]
    );

    let tools = admitted(Admission::default());
    let act = definitions.iter().find(|d| d["name"] == ACT_TOOL).unwrap();
    let shared = &act["inputSchema"]["properties"];
    for tool in members(ACT_TOOL, &tools) {
        for (key, schema) in tool.definition()["inputSchema"]["properties"]
            .as_object()
            .unwrap()
        {
            let combined = &shared[key];
            let mut variants = combined
                .get("anyOf")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_else(|| vec![combined.clone()]);
            assert!(
                variants
                    .drain(..)
                    .any(|variant| variant["type"] == schema["type"]
                        && variant.get("items") == schema.get("items")
                        && (variant.get("enum").is_none()
                            || variant.get("enum") == schema.get("enum"))),
                "{}: {key}",
                tool.name
            );
        }
    }
}

#[test]
fn schema_merge_deduplicates_shapes_and_relaxes_string_enums() {
    let mut schema = json!({"type": "boolean", "description": "first"});
    merge_property_schema(
        &mut schema,
        &json!({"type": "boolean", "description": "second"}),
    );
    assert!(schema.get("anyOf").is_none());
    merge_property_schema(&mut schema, &json!({"type": "integer"}));
    merge_property_schema(
        &mut schema,
        &json!({"type": "integer", "description": "again"}),
    );
    assert_eq!(schema["anyOf"].as_array().unwrap().len(), 2);
    let mut string = json!({"type": "string", "enum": ["one"]});
    merge_property_schema(&mut string, &json!({"type": "string"}));
    assert_eq!(string["type"], "string");
    assert!(string.get("enum").is_none());
}

#[test]
fn arguments_merge_from_both_places_and_a_duplicate_is_refused() {
    let both = Map::from_iter([
        ("command".to_string(), Value::from("snapshot")),
        ("arguments".to_string(), json!({ "app": "A" })),
        ("interactive_only".to_string(), Value::Bool(true)),
    ]);
    let merged = merge(&both).expect("merges");
    assert_eq!(merged["app"], "A");
    assert_eq!(merged["interactive_only"], true);
    let twice = Map::from_iter([
        ("arguments".to_string(), json!({ "app": "A" })),
        ("app".to_string(), Value::from("B")),
    ]);
    assert!(merge(&twice).expect_err("duplicate").contains("both"));
}
