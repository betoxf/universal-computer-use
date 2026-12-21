use super::*;

#[test]
fn content_containers_prove_a_native_tree() {
    for role in [
        "scrollarea",
        "table",
        "outline",
        "list",
        "row",
        "cell",
        "grid",
    ] {
        assert!(is_native_content_role(role), "{role}");
    }
}

#[test]
fn window_chrome_and_generic_groups_prove_nothing() {
    for role in [
        "window",
        "button",
        "group",
        "toolbar",
        "statictext",
        "textfield",
        "webarea",
    ] {
        assert!(!is_native_content_role(role), "{role}");
    }
}
