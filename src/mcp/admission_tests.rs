use super::tests::sample;
use super::*;

fn served(admission: Admission) -> Vec<Tool> {
    admitted(admission)
}

fn minimal_call(tool: &Tool) -> Map<String, Value> {
    let definition = tool.definition();
    let properties = &definition["inputSchema"]["properties"];
    let required = definition["inputSchema"]["required"].as_array();
    required
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|name| (name.to_string(), sample(&properties[name])))
        .collect()
}

#[test]
fn each_access_rule_agrees_with_what_the_parsed_command_says() {
    let mut checked = 0;
    for tool in tools() {
        let argv = tool.argv(&minimal_call(&tool)).expect("argv");
        let Ok(cli) = Cli::try_parse_from(std::iter::once("agent-desktop".to_string()).chain(argv))
        else {
            continue;
        };
        let mutating = cli.command.expect("a command").is_mutating();
        let rule = command_access(&tool.path);
        assert_eq!(
            mutating,
            rule == CommandAccess::Mutating,
            "{} is {rule:?} but is_mutating() is {mutating}",
            tool.name
        );
        checked += 1;
    }
    assert!(checked > 60, "only {checked} commands were compared");
}

#[test]
fn a_read_only_server_serves_the_commands_that_can_change_nothing() {
    let names = served(Admission {
        read_only: true,
        ..Default::default()
    })
    .into_iter()
    .map(|tool| tool.name)
    .collect::<Vec<_>>();
    for served in [
        "desktop_snapshot",
        "desktop_wait",
        "desktop_screenshot",
        "desktop_clipboard_get",
        "desktop_permissions",
        "desktop_session_list",
        "desktop_trace_show",
    ] {
        assert!(names.iter().any(|name| name == served), "{served}");
    }
    for changing in [
        "desktop_click",
        "desktop_clipboard_set",
        "desktop_launch",
        "desktop_session_start",
        "desktop_trace_export",
        "desktop_batch",
        "desktop_sandbox_exec",
    ] {
        assert!(!names.iter().any(|name| name == changing), "{changing}");
    }
    assert!(served(Admission::default()).len() > names.len());
}

#[test]
fn a_call_mutates_when_an_argument_makes_its_command_mutating() {
    let screenshot = served(Admission {
        read_only: true,
        ..Default::default()
    })
    .into_iter()
    .find(|tool| tool.name == "desktop_screenshot")
    .expect("served");
    let path = Map::from_iter([("output_path".to_string(), Value::from("/tmp/x.png"))]);
    assert!(screenshot.mutates(&path));
    assert!(!screenshot.mutates(&Map::new()));

    let permissions = served(Admission {
        read_only: true,
        ..Default::default()
    })
    .into_iter()
    .find(|tool| tool.name == "desktop_permissions")
    .expect("served");
    assert!(!permissions.mutates(&Map::new()));
    assert!(!permissions.mutates(&Map::from_iter([("guide".into(), false.into())])));
    assert!(permissions.mutates(&Map::from_iter([("guide".into(), true.into())])));
}

fn headed(mode: HeadedMode) -> Vec<Tool> {
    admitted(Admission {
        headed: mode,
        ..Default::default()
    })
}

fn headed_argument(tools: &[Tool], name: &str) -> Option<Value> {
    let tool = tools.iter().find(|tool| tool.name == name)?;
    Some(tool.definition()["inputSchema"]["properties"]["headed"].clone())
}

#[test]
fn a_server_that_cannot_run_headed_serves_no_tool_that_needs_it() {
    let tools = headed(HeadedMode::Off);
    for tool in &tools {
        assert!(!needs_headed(&tool.path), "{} is served", tool.name);
    }
    for name in [
        "desktop_focus_window",
        "desktop_dismiss_notification",
        "desktop_dismiss_all_notifications",
        "desktop_notification_action",
    ] {
        assert!(!tools.iter().any(|tool| tool.name == name), "{name}");
        assert!(
            headed(HeadedMode::PerCall)
                .iter()
                .any(|tool| tool.name == name),
            "{name}"
        );
    }
    assert!(tools.iter().any(|tool| tool.name == "desktop_click"));
    assert!(headed_argument(&tools, "desktop_click").is_some_and(|argument| argument.is_null()));
}

#[test]
fn a_per_call_server_gives_every_mutating_tool_a_headed_argument() {
    let tools = headed(HeadedMode::PerCall);
    for tool in &tools {
        let argument = headed_argument(&tools, &tool.name).expect("served");
        let mutating = command_access(&tool.path) == CommandAccess::Mutating
            && tool.name != "desktop_sandbox_exec";
        assert_eq!(argument["type"] == "boolean", mutating, "{}", tool.name);
    }
    for name in [
        "desktop_clipboard_set",
        "desktop_clipboard_clear",
        "desktop_hover",
    ] {
        assert!(
            headed_argument(&tools, name).is_some_and(|argument| argument["type"] == "boolean")
        );
    }
    let clipboard = tools
        .iter()
        .find(|tool| tool.name == "desktop_clipboard_set")
        .expect("served");
    let call = |headed: Value| {
        Map::from_iter([
            ("text".to_string(), Value::from("a")),
            ("headed".to_string(), headed),
        ])
    };
    assert!(
        clipboard
            .argv(&call(Value::Bool(true)))
            .expect("argv")
            .contains(&"--headed".to_string())
    );
    assert!(
        !clipboard
            .argv(&call(Value::Bool(false)))
            .expect("argv")
            .contains(&"--headed".to_string())
    );
    assert!(
        clipboard
            .argv(&call(Value::from("yes")))
            .expect_err("not a boolean")
            .contains("boolean")
    );
}

#[test]
fn an_always_headed_server_serves_headed_tools_without_a_per_call_argument() {
    let tools = headed(HeadedMode::Always);
    assert!(
        tools
            .iter()
            .any(|tool| tool.name == "desktop_clipboard_set")
    );
    assert!(
        headed_argument(&tools, "desktop_clipboard_set").is_some_and(|argument| argument.is_null())
    );
}
