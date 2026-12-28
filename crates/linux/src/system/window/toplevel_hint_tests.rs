use super::*;

fn handle(title: &str, app_id: &str) -> ToplevelHint {
    ToplevelHint {
        title: Some(title.to_owned()),
        app_id: Some(app_id.to_owned()),
        ..ToplevelHint::default()
    }
}

#[test]
fn twins_with_one_title_and_app_id_are_ambiguous() {
    let handles = [handle("TWIN", "org.twin"), handle("TWIN", "org.twin")];
    assert_eq!(
        classify("TWIN", Some("org.twin"), &handles),
        HintMatch::Ambiguous
    );
}

#[test]
fn a_second_handle_with_no_frame_makes_the_one_frame_ambiguous() {
    let handles = [handle("FM", "org.fm"), handle("FM", "org.fm")];
    assert_eq!(classify("FM", None, &handles), HintMatch::Ambiguous);
}

#[test]
fn one_handle_with_the_title_and_app_id_is_a_hint() {
    let handles = [handle("A", "org.a"), handle("B", "org.b")];
    assert_eq!(classify("B", Some("org.b"), &handles), HintMatch::Hint);
}

#[test]
fn an_app_hint_that_differs_splits_two_equal_titles() {
    let handles = [handle("T", "org.one"), handle("T", "org.two")];
    assert_eq!(classify("T", None, &handles), HintMatch::Ambiguous);
    assert_eq!(classify("T", Some("org.two"), &handles), HintMatch::Hint);
}

#[test]
fn no_handle_with_the_title_is_none() {
    let handles = [handle("A", "org.a")];
    assert_eq!(classify("Z", None, &handles), HintMatch::None);
    assert_eq!(classify("A", Some("org.z"), &handles), HintMatch::None);
    assert_eq!(classify("A", None, &[]), HintMatch::None);
}

#[test]
fn a_closed_handle_does_not_count_toward_a_match() {
    let mut gone = handle("T", "org.t");
    gone.closed = true;
    let handles = [gone, handle("T", "org.t")];
    assert_eq!(classify("T", None, &handles), HintMatch::Hint);
}

fn reporting(title: &str, activated: bool) -> ToplevelHint {
    ToplevelHint {
        activated,
        activation_known: true,
        ..handle(title, "org.app")
    }
}

#[test]
fn the_activated_toplevel_must_be_the_one_titled_like_the_active_frame() {
    let agree = [reporting("A", true), reporting("B", false)];
    assert!(activated_agrees("A", &agree));
    assert!(
        !activated_agrees("B", &agree),
        "another toplevel is activated"
    );
    let two = [reporting("A", true), reporting("A", true)];
    assert!(!activated_agrees("A", &two), "two toplevels are activated");
    let conflicting = [reporting("A", true), reporting("B", true)];
    assert!(
        !activated_agrees("A", &conflicting),
        "several differently-titled toplevels are activated"
    );
    let same_title = [reporting("A", true), reporting("A", false)];
    assert!(
        !activated_agrees("A", &same_title),
        "a same-title toplevel makes the join ambiguous"
    );
    let none = [reporting("A", false)];
    assert!(!activated_agrees("A", &none), "no toplevel is activated");
    let blank = [reporting("   ", true)];
    assert!(
        !activated_agrees("   ", &blank),
        "a blank title names no toplevel"
    );
    assert!(!activated_agrees("", &[reporting("", true)]), "nor does it");
    let closed = [
        ToplevelHint {
            closed: true,
            ..reporting("A", true)
        },
        reporting("B", true),
    ];
    assert!(
        !activated_agrees("A", &closed),
        "a closed handle never counts"
    );
}

#[test]
fn a_compositor_that_gives_no_activation_state_cannot_prove_the_active_toplevel() {
    assert!(!activated_agrees("A", &[handle("B", "org.b")]));
    assert!(!activated_agrees("A", &[]));
}
