use super::{is_sensitive_text_command, read_text, resolve_input};
use crate::{Cli, Commands};
use agent_desktop_core::AppError;
use clap::Parser;
use serde_json::json;
use std::io::Cursor;

fn parsed(args: &[&str]) -> Commands {
    Cli::try_parse_from(args).unwrap().command.unwrap()
}

fn batch_args(command: &Commands) -> &crate::cli_args::batch::BatchArgs {
    let Commands::Batch(args) = command else {
        panic!("expected a batch command");
    };
    args
}

fn batch_json(command: &Commands) -> &str {
    &batch_args(command).commands_json
}

#[test]
fn stdin_text_preserves_empty_input_unicode_crlf_and_trailing_newlines() {
    assert_eq!(read_text(Cursor::new(b"")).unwrap(), "");
    let text = "first\r\nsecond\n世界";
    assert_eq!(read_text(Cursor::new(text.as_bytes())).unwrap(), text);
}

#[test]
fn stdin_text_accepts_the_limit_and_rejects_one_extra_byte() {
    let input = vec![b'x'; 128 * 1024];
    assert_eq!(read_text(Cursor::new(input)).unwrap().len(), 128 * 1024);
    let error = read_text(Cursor::new(vec![b'x'; 128 * 1024 + 1])).unwrap_err();
    assert!(error.to_string().contains("128 KiB"));
}

#[test]
fn stdin_text_rejects_invalid_utf8_and_nul_without_echoing_input() {
    for input in [b"private-marker\xff".as_slice(), b"private-marker\0"] {
        let error = read_text(Cursor::new(input)).unwrap_err();
        assert_eq!(error.code(), "INVALID_ARGS");
        assert!(!error.to_string().contains("private-marker"));
    }
}

#[test]
fn stdin_read_failures_are_generic() {
    struct Failure;

    impl std::io::Read for Failure {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("private marker"))
        }
    }

    let error = read_text(Failure).unwrap_err();
    assert_eq!(error.code(), "INVALID_ARGS");
    assert!(!error.to_string().contains("private marker"));
}

#[test]
fn stdin_flags_conflict_with_other_input_sources() {
    use clap::Parser;
    for args in [
        vec!["ad", "type", "@s8f3k2p9:e1"],
        vec!["ad", "set-value", "@s8f3k2p9:e1"],
        vec!["ad", "clipboard-set"],
    ] {
        let parse = |extra: &[&str]| crate::Cli::try_parse_from(args.iter().chain(extra).copied());
        let mut command = parse(&["--stdin"]).unwrap().command.unwrap();
        assert!(super::input(&mut command).is_some());
        assert!(parse(&["text", "--stdin"]).is_err());
        let mut literal = parse(&["--", "--stdin"]).unwrap().command.unwrap();
        assert!(super::input(&mut literal).is_none());
        if args[1] == "clipboard-set" {
            for flag in ["--image", "--file-url"] {
                assert!(parse(&["--stdin", flag, "file"]).is_err());
            }
        } else {
            assert!(parse(&[]).is_err());
        }
    }
}

#[test]
fn batch_dash_reads_the_json_from_stdin() {
    let json = r#"[{"command":"version"}]"#;
    let mut command = parsed(&["ad", "batch", "-"]);
    resolve_input(&mut command, Cursor::new(json), false).unwrap();
    assert_eq!(batch_json(&command), json);
}

#[test]
fn batch_argument_other_than_dash_leaves_stdin_unread() {
    let json = r#"[{"command":"version"}]"#;
    let mut stdin = Cursor::new("unread");
    let mut command = parsed(&["ad", "batch", json]);
    resolve_input(&mut command, &mut stdin, false).unwrap();
    assert_eq!(batch_json(&command), json);
    assert_eq!(stdin.position(), 0);
}

#[test]
fn batch_dash_marks_the_batch_as_read_from_stdin() {
    let json = r#"[{"command":"version"}]"#;
    let mut piped = parsed(&["ad", "batch", "-"]);
    resolve_input(&mut piped, Cursor::new(json), false).unwrap();
    assert!(batch_args(&piped).from_stdin);

    let mut inline = parsed(&["ad", "batch", json]);
    resolve_input(&mut inline, Cursor::new("unread"), false).unwrap();
    assert!(!batch_args(&inline).from_stdin);
}

#[test]
fn batch_dash_reports_the_size_of_oversize_valid_utf8_at_the_cap() {
    let limit = crate::batch::preparation::MAX_BATCH_JSON_BYTES;
    let mut body = " ".repeat(limit);
    body.push('世');
    body.push_str(&" ".repeat(limit));
    let mut reader = Cursor::new(body);
    let error = resolve_input(&mut parsed(&["ad", "batch", "-"]), &mut reader, false).unwrap_err();
    let invalid = "stdin must contain valid UTF-8 text";

    assert_eq!(error.code(), "INVALID_ARGS");
    assert!(
        !error.to_string().contains(invalid),
        "a valid UTF-8 document over the limit must not report a decode failure: {error}"
    );
    let AppError::Adapter(error) = error else {
        panic!("the limit is reported as an adapter error");
    };
    assert_eq!(
        error.details.unwrap(),
        serde_json::json!({ "actual_bytes": limit + 1, "max_bytes": limit })
    );
    assert!(
        reader.position() as usize <= limit + 1 + 3,
        "the read stopped {} bytes into a {} byte input",
        reader.position(),
        limit
    );
}

#[test]
fn batch_dash_refuses_non_utf8_input() {
    let mut command = parsed(&["ad", "batch", "-"]);
    let error = resolve_input(&mut command, Cursor::new(vec![0xff, 0xfe]), false).unwrap_err();
    assert_eq!(error.code(), "INVALID_ARGS");
    assert!(error.to_string().contains("valid UTF-8"));
}

#[test]
fn terminal_stdin_is_refused_for_batch_dash_and_for_stdin_flags() {
    let mut batch = parsed(&["ad", "batch", "-"]);
    let error = resolve_input(&mut batch, Cursor::new(""), true).unwrap_err();
    assert_eq!(error.code(), "INVALID_ARGS");
    assert!(error.to_string().contains("batch - requires a pipe"));

    let mut typed = parsed(&["ad", "type", "@s8f3k2p9:e1", "--stdin"]);
    let error = resolve_input(&mut typed, Cursor::new(""), true).unwrap_err();
    assert!(error.to_string().contains("--stdin requires a pipe"));
}

#[test]
fn batch_dash_drops_one_leading_utf8_byte_order_mark() {
    let json = r#"[{"command":"version"}]"#;
    let mut command = parsed(&["ad", "batch", "-"]);
    let with_bom = [&[0xEF, 0xBB, 0xBF][..], json.as_bytes()].concat();
    resolve_input(&mut command, Cursor::new(with_bom), false).unwrap();
    assert_eq!(batch_json(&command), json);
}

#[test]
fn bom_does_not_eat_into_the_batch_limit() {
    let limit = crate::batch::preparation::MAX_BATCH_JSON_BYTES;
    let body = " ".repeat(limit);
    let with_bom = [&[0xEF, 0xBB, 0xBF][..], body.as_bytes()].concat();
    let mut command = parsed(&["ad", "batch", "-"]);
    resolve_input(&mut command, Cursor::new(with_bom), false).unwrap();
    assert_eq!(batch_json(&command).len(), limit);

    let over = " ".repeat(limit + 1);
    let with_bom = [&[0xEF, 0xBB, 0xBF][..], over.as_bytes()].concat();
    let error = resolve_input(
        &mut parsed(&["ad", "batch", "-"]),
        Cursor::new(with_bom),
        false,
    )
    .unwrap_err();
    assert_eq!(error.code(), "INVALID_ARGS");
    assert!(error.to_string().contains("input limit"));
}

#[test]
fn batch_dash_reads_a_byte_order_mark_split_across_reads() {
    struct Trickle(Vec<u8>);

    impl std::io::Read for Trickle {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.0.is_empty() || buf.is_empty() {
                return Ok(0);
            }
            buf[0] = self.0.remove(0);
            Ok(1)
        }
    }

    let json = r#"[{"command":"version"}]"#;
    let with_bom = [&[0xEF, 0xBB, 0xBF][..], json.as_bytes()].concat();
    let mut command = parsed(&["ad", "batch", "-"]);
    resolve_input(&mut command, Trickle(with_bom), false).unwrap();
    assert_eq!(batch_json(&command), json);
}

#[test]
fn written_text_is_the_sensitive_input_and_a_read_value_is_not() {
    for args in [
        vec!["ad", "type", "@s8f3k2p9:e1", "--stdin"],
        vec!["ad", "set-value", "@s8f3k2p9:e1", "--stdin"],
        vec!["ad", "clipboard-set", "--stdin"],
    ] {
        let mut command = parsed(&args);
        assert!(super::input(&mut command).is_some());
        assert!(is_sensitive_text_command(&command), "{}", args[1]);
    }
    let mut reading = parsed(&["ad", "get", "@s8f3k2p9:e1"]);
    assert!(super::input(&mut reading).is_none());
    assert!(!is_sensitive_text_command(&reading));
}

#[test]
fn stdin_batch_results_drop_written_text_and_keep_read_values() {
    for (command, writes_text) in [
        (parsed(&["ad", "type", "@s8f3k2p9:e1", "--stdin"]), true),
        (
            parsed(&["ad", "set-value", "@s8f3k2p9:e1", "--stdin"]),
            true,
        ),
        (parsed(&["ad", "clipboard-set", "--stdin"]), true),
        (parsed(&["ad", "get", "@s8f3k2p9:e1"]), false),
    ] {
        let redact = is_sensitive_text_command(&command);

        let success = super::redact_result(Ok(inline_readback()), redact).unwrap();
        assert_eq!(success["post_state"].get("value").is_some(), !writes_text);
        assert_eq!(success["post_state"]["role"], "textfield");

        let error = super::redact_result(Err(readback_failure()), redact).unwrap_err();
        let AppError::Adapter(error) = error else {
            panic!("an adapter error stays an adapter error");
        };
        let details = error.details.expect("details survive redaction");
        assert_eq!(details.get("value").is_some(), !writes_text);
        assert_eq!(details["post_state"].get("value").is_some(), !writes_text);
        assert_eq!(details["post_state"]["role"], "textfield");
    }
}

#[test]
fn inline_batch_results_keep_written_text() {
    for command in [
        parsed(&["ad", "type", "@s8f3k2p9:e1", "--stdin"]),
        parsed(&["ad", "set-value", "@s8f3k2p9:e1", "--stdin"]),
        parsed(&["ad", "clipboard-set", "--stdin"]),
    ] {
        assert!(is_sensitive_text_command(&command));
        let success = super::redact_result(Ok(inline_readback()), false).unwrap();
        assert_eq!(success["post_state"]["value"], "secret");
        let error = super::redact_result(Err(readback_failure()), false).unwrap_err();
        let AppError::Adapter(error) = error else {
            panic!("an adapter error stays an adapter error");
        };
        let details = error.details.expect("details survive");
        assert_eq!(details["value"], "secret");
        assert_eq!(details["post_state"]["value"], "secret");
    }
}

fn inline_readback() -> serde_json::Value {
    json!({
        "post_state": { "role": "textfield", "value": "secret" },
        "disposition": { "delivery": "delivered_verified", "retry": "unsafe" },
    })
}

fn readback_failure() -> AppError {
    let mut details = inline_readback();
    details["kind"] = json!("post_action_verification");
    details["value"] = json!("secret");
    AppError::Adapter(
        agent_desktop_core::AdapterError::new(
            agent_desktop_core::ErrorCode::ActionFailed,
            "readback failed",
        )
        .with_details(details),
    )
}
