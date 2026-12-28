use super::mouse_click;
use crate::cli_args::actions::MouseClickArgs;
use crate::test_noop_ops::NoopAdapter;
use agent_desktop_core::context::CommandContext;

fn args(xy: Option<&str>, window_id: Option<&str>, window_xy: Option<&str>) -> MouseClickArgs {
    serde_json::from_value(serde_json::json!({
        "xy": xy, "window_id": window_id, "window_xy": window_xy
    }))
    .unwrap()
}

#[test]
fn mixed_or_missing_point_forms_are_invalid_args() {
    let context = CommandContext::default();
    for bad in [
        args(Some("1,2"), Some("w-1"), Some("3,4")),
        args(None, Some("w-1"), None),
        args(None, None, Some("3,4")),
        args(None, None, None),
    ] {
        let err = mouse_click(bad, &NoopAdapter, &context).unwrap_err();
        assert_eq!(err.code(), "INVALID_ARGS");
    }
}

#[test]
fn the_window_form_resolves_to_its_window_and_point() {
    let resolved = args(None, Some("w-1"), Some("3,4"))
        .resolved_point()
        .unwrap();
    assert_eq!(resolved, (3.0, 4.0, Some("w-1".to_string())));
}

#[test]
fn an_app_may_name_the_window_of_an_absolute_point_and_never_a_relative_one() {
    let mut named = args(Some("1,2"), Some("w-1"), None);
    assert!(named.resolved_point().is_err());
    named.app = Some("Notes".into());
    assert_eq!(
        named.resolved_point().unwrap(),
        (1.0, 2.0, Some("w-1".to_string()))
    );

    let mut relative = args(None, Some("w-1"), Some("3,4"));
    relative.app = Some("Notes".into());
    assert!(relative.resolved_point().is_err());
}

#[test]
fn the_absolute_form_resolves_without_a_window() {
    let resolved = args(Some("1,2"), None, None).resolved_point().unwrap();
    assert_eq!(resolved, (1.0, 2.0, None));
}

#[test]
fn window_form_reaches_the_adapter_without_headed_policy() {
    let err = mouse_click(
        args(None, Some("w-1"), Some("3,4")),
        &NoopAdapter,
        &CommandContext::default(),
    )
    .unwrap_err();

    assert_eq!(err.code(), "PLATFORM_NOT_SUPPORTED");
}
