use std::collections::BTreeMap;
use std::path::PathBuf;

use super::*;
use crate::system::display::session_capabilities::SESSION_ENDPOINT_VARIABLES;

fn options() -> LaunchOptions {
    LaunchOptions::default()
}

#[test]
fn a_bad_argument_environment_or_directory_is_invalid_before_any_spawn() {
    let nul = LaunchOptions {
        args: vec!["a\0b".to_owned()],
        ..options()
    };
    let env = |key: &str, value: &str| LaunchOptions {
        env: BTreeMap::from([(key.to_owned(), value.to_owned())]),
        ..options()
    };
    let missing = LaunchOptions {
        cwd: Some(PathBuf::from("/nonexistent/dir")),
        ..options()
    };
    for bad in [nul, env("", "v"), env("A=B", "v"), env("A", "v\0"), missing] {
        let error = validate_in(&bad, false).expect_err("invalid");
        assert_eq!(error.code, ErrorCode::InvalidArgs);
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    }
    assert!(validate_in(&env("FINE", "1"), false).is_ok());
}

#[test]
fn a_sandbox_guest_refuses_an_override_of_a_sandbox_owned_endpoint_before_spawn() {
    let env = |key: &str| LaunchOptions {
        env: BTreeMap::from([(key.to_owned(), "x".to_owned())]),
        ..options()
    };
    for key in SESSION_ENDPOINT_VARIABLES {
        let error = validate_in(&env(key), true).expect_err("refused");
        assert_eq!(error.code, ErrorCode::InvalidArgs);
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
        assert!(error.message.contains(key));
        assert!(error.suggestion.is_some());
        assert!(validate_in(&env(key), false).is_ok());
    }
    assert!(validate_in(&env("FINE"), true).is_ok());
}
