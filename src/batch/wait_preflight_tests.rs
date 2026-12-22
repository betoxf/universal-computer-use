#[test]
fn a_bad_wait_entry_rejects_the_whole_batch_before_anything_runs() {
    let input = r#"[{"command":"status","args":{}},{"command":"wait","args":{"ms":50,"app":"X"}}]"#;
    let error = match super::preparation::prepare(
        input,
        &agent_desktop_core::PermissionReport::default(),
        &agent_desktop_core::context::CommandContext::default(),
    ) {
        Ok(_) => panic!("the bad wait entry must reject the batch"),
        Err(error) => error,
    };
    assert_eq!(error.code(), "INVALID_ARGS");
}
