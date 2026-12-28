use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Stdio};

fn binary() -> Command {
    Command::new(env!("CARGO_BIN_EXE_agent-desktop"))
}

fn serve(requests: &[Value], args: &[&str]) -> Vec<Value> {
    let mut child = binary()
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

#[test]
fn mcp_tool_calls_run_the_cli_command_and_return_its_envelope() {
    let responses = serve(
        &[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
                    "params": { "protocolVersion": "2025-11-25", "capabilities": {},
                                "clientInfo": { "name": "test", "version": "0" } } }),
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            call(2, "desktop_version", json!({})),
            call(
                3,
                "desktop_skills_get",
                json!({ "name": "desktop", "reference": null }),
            ),
        ],
        &[],
    );
    assert_eq!(responses.len(), 3, "{responses:?}");
    assert_eq!(responses[0]["result"]["protocolVersion"], "2025-11-25");
    let version = &responses[1]["result"];
    assert_eq!(version["isError"], false, "{version}");
    assert_eq!(version["structuredContent"]["command"], "version");
    assert_eq!(
        version["structuredContent"]["data"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    let skill = &responses[2]["result"];
    assert_eq!(skill["isError"], false, "{skill}");
    assert!(
        skill["structuredContent"]["data"]["content"]
            .as_str()
            .is_some_and(|text| !text.is_empty())
    );
}

#[test]
fn mcp_read_only_server_lists_no_mutating_command_and_refuses_a_mutating_call() {
    let responses = serve(
        &[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
            call(2, "desktop_click", json!({ "ref_id": "@s8f3k2p9:e1" })),
            call(
                3,
                "desktop_screenshot",
                json!({ "output_path": "/tmp/x.png" }),
            ),
            call(4, "desktop_version", json!({})),
        ],
        &["--read-only"],
    );
    let names = responses[0]["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect::<Vec<_>>();
    assert!(names.contains(&"desktop_screenshot"), "{names:?}");
    assert!(!names.contains(&"desktop_click"), "{names:?}");
    assert_eq!(responses[1]["error"]["code"], -32602, "{responses:?}");
    assert_eq!(responses[2]["result"]["isError"], true, "{responses:?}");
    assert!(responses[2]["result"].get("structuredContent").is_none());
    assert_eq!(responses[3]["result"]["isError"], false, "{responses:?}");
}

#[test]
fn mcp_server_global_flags_reach_every_call() {
    let responses = serve(
        &[call(1, "desktop_session_list", json!({}))],
        &["--debug", "--screenshot", "x.html"],
    );
    let result = &responses[0]["result"];
    assert_eq!(result["isError"], true, "{result}");
    assert_eq!(
        result["structuredContent"]["error"]["message"],
        "--debug supports snapshot and click only"
    );
}

#[test]
fn mcp_sandbox_exec_reaches_the_sandbox_when_the_server_has_globals() {
    let name = format!("missing-{}", std::process::id());
    let responses = serve(
        &[
            call(
                1,
                "desktop_sandbox_exec",
                json!({ "name": name, "args": ["snapshot", "--app", "Finder"] }),
            ),
            call(
                2,
                "desktop_sandbox_exec",
                json!({
                    "name": format!("{name}-guest"),
                    "args": ["--session=guest", "--headed", "snapshot", "--app", "Finder"],
                }),
            ),
        ],
        &[
            "--session=server",
            "--headed",
            "--trace=/tmp/mcp-sandbox-trace",
        ],
    );
    assert_eq!(responses.len(), 2, "{responses:?}");
    for response in &responses {
        let result = &response["result"];
        assert_eq!(result["isError"], true, "{result}");
        assert!(result.get("structuredContent").is_none(), "{result}");
        let envelope: Value = serde_json::from_str(
            result["content"][0]["text"]
                .as_str()
                .expect("exec passes the host's envelope through as text"),
        )
        .expect("the host's envelope is still JSON");
        assert_eq!(envelope["error"]["code"], "SANDBOX_NOT_FOUND", "{result}");
    }
}

#[test]
fn malformed_messages_get_errors_and_the_server_keeps_serving() {
    let responses = serve(
        &[
            json!([{ "jsonrpc": "2.0", "id": 9, "method": "tools/list" }]),
            json!(42),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "no/such/method" }),
            call(4, "desktop_skills_get", json!({ "name": "a\u{0}b" })),
            call(5, "desktop_version", json!({})),
        ],
        &[],
    );
    let codes = responses
        .iter()
        .map(|response| (response["id"].clone(), response["error"]["code"].clone()))
        .collect::<Vec<_>>();
    assert_eq!(codes[0], (Value::Null, json!(-32600)), "{responses:?}");
    assert_eq!(codes[1], (Value::Null, json!(-32600)), "{responses:?}");
    assert_eq!(codes[2], (json!(2), json!(-32601)), "{responses:?}");
    let nul = &responses[3]["result"];
    assert!(
        nul["content"][0]["text"]
            .as_str()
            .is_some_and(|text| text.starts_with("Cannot run agent-desktop")),
        "{nul}"
    );
    assert_eq!(responses[4]["result"]["isError"], false);
}

struct Dialogue {
    child: std::process::Child,
    stdin: Option<std::process::ChildStdin>,
    stdout: std::io::BufReader<std::process::ChildStdout>,
    next_id: i64,
}

impl Dialogue {
    fn open(args: &[&str], home: &std::path::Path, env_session: Option<&str>) -> Self {
        let mut command = binary();
        command
            .arg("mcp")
            .args(args)
            .env("AGENT_DESKTOP_HOME", home)
            .env_remove("AGENT_DESKTOP_SESSION")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        if let Some(id) = env_session {
            command.env("AGENT_DESKTOP_SESSION", id);
        }
        let mut child = command.spawn().expect("binary starts");
        let stdin = child.stdin.take();
        let stdout = std::io::BufReader::new(child.stdout.take().expect("stdout"));
        Self {
            child,
            stdin,
            stdout,
            next_id: 1,
        }
    }

    fn tool(&mut self, name: &str, arguments: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let stdin = self.stdin.as_mut().expect("stdin open");
        writeln!(stdin, "{}", call(id, name, arguments)).expect("request written");
        let mut line = String::new();
        std::io::BufRead::read_line(&mut self.stdout, &mut line).expect("response read");
        let response: Value = serde_json::from_str(&line).expect("one JSON-RPC message per line");
        assert_eq!(response["id"], id, "{response}");
        response["result"]["structuredContent"].clone()
    }

    fn session_id(&mut self) -> Value {
        self.tool("desktop_status", json!({}))["data"]["session_id"].clone()
    }

    fn close(mut self) {
        drop(self.stdin.take());
        assert!(self.child.wait().expect("server exits").success());
    }
}

fn isolated_home(label: &str) -> std::path::PathBuf {
    let home = std::env::temp_dir().join(format!("ad-mcp-{label}-{}", std::process::id()));
    private_dir(&home);
    home
}

#[cfg(unix)]
fn private_dir(dir: &std::path::Path) {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .expect("home created");
}

#[cfg(target_os = "windows")]
fn private_dir(dir: &std::path::Path) {
    use agent_desktop_core::PrivateFileOps;
    agent_desktop_windows::WindowsPrivateFile
        .ensure_private(dir)
        .expect("home created");
}

fn started_id(dialogue: &mut Dialogue) -> String {
    let started = dialogue.tool("desktop_session_start", json!({ "no_trace": true }));
    assert_eq!(started["ok"], true, "{started}");
    started["data"]["session_id"]
        .as_str()
        .expect("session id")
        .to_owned()
}

#[test]
fn a_session_started_over_mcp_is_the_one_later_calls_act_in_until_it_ends() {
    let home = isolated_home("adopt");
    let mut dialogue = Dialogue::open(&[], &home, None);
    assert_eq!(dialogue.session_id(), Value::Null);
    let id = started_id(&mut dialogue);
    assert_eq!(dialogue.session_id(), json!(id));
    let ended = dialogue.tool("desktop_session_end", json!({}));
    assert_eq!(ended["ok"], true, "{ended}");
    assert_eq!(dialogue.session_id(), Value::Null);
    dialogue.close();
}

#[test]
fn a_pinned_session_is_never_replaced_by_a_started_one() {
    for (args, env_session) in [
        (&["--session=pinned-a"][..], None),
        (&[][..], Some("pinned-b")),
    ] {
        let home = isolated_home("pinned");
        let mut dialogue = Dialogue::open(args, &home, env_session);
        let pinned = dialogue.session_id();
        assert!(pinned.is_string(), "{pinned}");
        started_id(&mut dialogue);
        assert_eq!(dialogue.session_id(), pinned);
        dialogue.close();
    }
}

#[test]
fn closing_the_server_ends_the_session_it_adopted() {
    let home = isolated_home("shutdown");
    let mut dialogue = Dialogue::open(&[], &home, None);
    let id = started_id(&mut dialogue);
    dialogue.close();
    assert!(session_ended_at(&home, &id));
}

fn session_ended_at(home: &std::path::Path, id: &str) -> bool {
    let output = binary()
        .args(["session", "list"])
        .env("AGENT_DESKTOP_HOME", home)
        .env_remove("AGENT_DESKTOP_SESSION")
        .output()
        .expect("list runs");
    let listed: Value = serde_json::from_slice(&output.stdout).expect("envelope");
    listed["data"]["sessions"]
        .as_array()
        .and_then(|sessions| sessions.iter().find(|s| s["session_id"] == json!(id)))
        .is_some_and(|session| session["ended_at"].is_number())
}

fn end_outside_the_server(home: &std::path::Path, id: &str) {
    let ended = binary()
        .args(["session", "end", id])
        .env("AGENT_DESKTOP_HOME", home)
        .env_remove("AGENT_DESKTOP_SESSION")
        .output()
        .expect("end runs");
    assert!(
        ended.status.success(),
        "session end failed: stdout={} stderr={}",
        String::from_utf8_lossy(&ended.stdout),
        String::from_utf8_lossy(&ended.stderr)
    );
}

#[test]
fn a_refusal_for_a_session_ended_outside_the_server_releases_it() {
    let home = isolated_home("wedge-release");
    let mut dialogue = Dialogue::open(&[], &home, None);
    let first = started_id(&mut dialogue);
    end_outside_the_server(&home, &first);
    let refused = dialogue.tool("desktop_status", json!({}));
    assert_eq!(refused["error"]["details"]["kind"], "session_ended");
    let status = dialogue.tool("desktop_status", json!({}));
    assert_eq!(status["ok"], true, "{status}");
    assert_eq!(status["data"]["session_id"], Value::Null);
    dialogue.close();
}

#[test]
fn a_new_start_succeeds_right_after_the_adopted_session_ended_outside_the_server() {
    let home = isolated_home("wedge-start");
    let mut dialogue = Dialogue::open(&[], &home, None);
    let first = started_id(&mut dialogue);
    end_outside_the_server(&home, &first);
    let second = started_id(&mut dialogue);
    assert_eq!(dialogue.session_id(), json!(second));
    dialogue.close();
}

#[test]
fn a_second_start_ends_the_session_it_replaces() {
    let home = isolated_home("replace");
    let mut dialogue = Dialogue::open(&[], &home, None);
    let first = started_id(&mut dialogue);
    let second = started_id(&mut dialogue);
    assert!(session_ended_at(&home, &first));
    assert!(!session_ended_at(&home, &second));
    assert_eq!(dialogue.session_id(), json!(second));
    dialogue.close();
    assert!(session_ended_at(&home, &second));
}
