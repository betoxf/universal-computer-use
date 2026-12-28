use super::*;

fn matching() -> OwnerEnv {
    OwnerEnv {
        marker: Some(GENERATION.to_string()),
        build: Some(build_identity()),
        payload_fd: Some("7".into()),
        display: Some(":7".into()),
        nonce: Some("abcdefgh".into()),
    }
}

#[test]
fn no_marker_is_a_usage_error_and_never_starts_the_owner() {
    let mut env = matching();
    env.marker = None;
    assert!(!env.is_for_this_build());
}

#[test]
fn a_build_identity_that_differs_never_starts_the_owner() {
    let mut env = matching();
    env.build = Some("0.0.0:1".into());
    assert!(!env.is_for_this_build());
    let mut missing = matching();
    missing.build = None;
    assert!(!missing.is_for_this_build());
}

#[test]
fn another_protocol_generation_never_starts_the_owner() {
    let mut env = matching();
    env.marker = Some((GENERATION + 1).to_string());
    assert!(!env.is_for_this_build());
}

#[test]
fn an_environment_for_this_build_starts_the_owner() {
    const CHILD: &str = "AD_OWNER_ENTRY_CHILD";
    if std::env::var_os(CHILD).is_some() {
        assert_eq!(run_from_env(), EXIT_FAILED);
        return;
    }
    let home = crate::system::test_support::scratch_dir::ScratchDir::new("owner-entry");
    let output = std::process::Command::new(std::env::current_exe().expect("the test binary"))
        .args([
            "--exact",
            "input::clipboard::owner::owner_entry::tests::an_environment_for_this_build_starts_the_owner",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .env(MARKER_ENV, GENERATION.to_string())
        .env(BUILD_IDENTITY_ENV, build_identity())
        .env(PAYLOAD_FD_ENV, "9999")
        .env(DISPLAY_ENV, ":7")
        .env(NONCE_ENV, "abcdefgh")
        .env("AGENT_DESKTOP_HOME", home.path())
        .output()
        .expect("the child test starts");
    assert!(
        output.status.success()
            && String::from_utf8_lossy(&output.stdout).contains("1 passed; 0 failed"),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let records = std::fs::read_dir(home.join("clipboard"))
        .expect("the owner made its record directory")
        .count();
    assert_eq!(records, 1, "the owner published why it stopped");
}
