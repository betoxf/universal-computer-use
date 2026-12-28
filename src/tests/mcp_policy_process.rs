use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Stdio};

fn serve(requests: &[Value], args: &[&str]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agent-desktop"))
        .arg("mcp")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("binary starts");
    let mut stdin = child.stdin.take().expect("stdin");
    for request in requests {
        writeln!(stdin, "{request}").expect("request written");
    }
    drop(stdin);
    let output = child
        .wait_with_output()
        .expect("server exits after stdin closes");
    assert!(output.status.success());
    let mut responses = String::from_utf8(output.stdout)
        .expect("utf-8")
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("one JSON-RPC message per line"))
        .collect::<Vec<_>>();
    responses.sort_by_key(|response| response["id"].as_i64());
    responses
}

fn call(id: i64, name: &str, arguments: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": { "name": name, "arguments": arguments } })
}

fn tool_names(response: &Value) -> Vec<&str> {
    response["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect()
}

fn list_request() -> Value {
    json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })
}

#[test]
fn a_plain_server_does_not_list_a_tool_that_needs_headed() {
    let responses = serve(
        &[
            list_request(),
            call(2, "desktop_clipboard_set", json!({ "text": "x" })),
        ],
        &[],
    );
    assert!(!tool_names(&responses[0]).contains(&"desktop_clipboard_set"));
    assert_eq!(responses[1]["error"]["code"], -32602, "{responses:?}");
}

#[test]
fn a_call_without_headed_is_refused_by_the_core_gate_and_a_bad_headed_is_refused_first() {
    let responses = serve(
        &[
            list_request(),
            call(2, "desktop_clipboard_set", json!({ "text": "x" })),
            call(3, "desktop_clipboard_clear", json!({})),
            call(
                4,
                "desktop_clipboard_set",
                json!({ "text": "x", "headed": "yes" }),
            ),
        ],
        &["--allow-headed"],
    );
    let names = tool_names(&responses[0]);
    assert!(names.contains(&"desktop_clipboard_set") && names.contains(&"desktop_clipboard_clear"));
    let clipboard = responses[0]["result"]["tools"]
        .as_array()
        .and_then(|tools| {
            tools
                .iter()
                .find(|tool| tool["name"] == "desktop_clipboard_set")
        })
        .expect("served");
    assert_eq!(
        clipboard["inputSchema"]["properties"]["headed"]["type"],
        "boolean"
    );
    for id in [1, 2] {
        let envelope = &responses[id]["result"]["structuredContent"];
        assert_eq!(envelope["error"]["code"], "POLICY_DENIED", "{responses:?}");
    }
    assert_eq!(responses[3]["result"]["isError"], true, "{responses:?}");
}

#[test]
fn every_headed_only_tool_that_needs_no_element_is_refused_headless_by_the_core_gate() {
    let calls = [
        ("desktop_clipboard_set", json!({ "text": "x" })),
        ("desktop_clipboard_clear", json!({})),
        ("desktop_hover", json!({ "xy": "5,5" })),
        ("desktop_mouse_move", json!({ "xy": "5,5" })),
        ("desktop_mouse_wheel", json!({ "x": 5, "y": 5 })),
        ("desktop_drag", json!({ "from_xy": "1,1", "to_xy": "2,2" })),
        ("desktop_focus_window", json!({ "app": "example" })),
        (
            "desktop_dismiss_notification",
            json!({ "index": 1, "expected_app": "example" }),
        ),
        ("desktop_dismiss_all_notifications", json!({})),
        (
            "desktop_notification_action",
            json!({ "index": 1, "action": "Open", "expected_app": "example" }),
        ),
    ];
    let requests = calls
        .iter()
        .zip(10..)
        .map(|((name, arguments), id)| call(id, name, arguments.clone()))
        .collect::<Vec<_>>();
    for batch in requests.chunks(8) {
        for response in serve(batch, &["--allow-headed"]) {
            let envelope = &response["result"]["structuredContent"];
            assert_eq!(envelope["error"]["code"], "POLICY_DENIED", "{response}");
        }
    }
}

#[test]
fn a_compact_server_serves_three_tools_and_runs_a_command_by_name() {
    let responses = serve(
        &[
            list_request(),
            call(2, "desktop_observe", json!({ "command": "version" })),
            call(3, "desktop_version", json!({})),
            call(
                4,
                "desktop_observe",
                json!({ "command": "screenshot", "output_path": "/tmp/x.png" }),
            ),
        ],
        &["--compact"],
    );
    assert_eq!(
        tool_names(&responses[0]),
        ["desktop_observe", "desktop_act", "desktop_batch"]
    );
    assert_eq!(responses[1]["result"]["isError"], false, "{responses:?}");
    assert_eq!(
        responses[1]["result"]["structuredContent"]["command"],
        "version"
    );
    assert_eq!(responses[2]["error"]["code"], -32602, "{responses:?}");
    assert_eq!(responses[3]["error"]["code"], -32602, "{responses:?}");
}
