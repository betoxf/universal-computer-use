use super::{
    foreground_targets, logical_frame, logical_point, require_clear, require_no_foreground,
    same_bus, screen_origin,
};
use crate::tree::{AtspiElement, Extents};
use agent_desktop_core::{
    AdapterError, DeclaredEffect, DeliverySemantics, Effect, ErrorCode, InteractionPolicy, Point,
    Rect,
};

fn node(path: &str) -> AtspiElement {
    AtspiElement::new(":1.42", path, 7)
}

fn paths(targets: &[AtspiElement]) -> Vec<&str> {
    targets.iter().map(AtspiElement::path).collect()
}

fn declared(kind: &'static str) -> Result<Option<DeclaredEffect>, AdapterError> {
    Ok(Some(DeclaredEffect {
        effect: Effect::FocusSteal,
        kind,
    }))
}

#[test]
fn only_the_windows_own_bus_name_is_the_same_application() {
    assert!(same_bus(":1.42", ":1.42"));
    assert!(!same_bus(":1.43", ":1.42"));
    assert!(!same_bus("", ""));
}

#[test]
fn a_declared_foreground_effect_is_refused_unsent_without_headed() {
    let declared = Some(DeclaredEffect {
        effect: Effect::FocusSteal,
        kind: "shows_menu",
    });

    let refusal = require_no_foreground(InteractionPolicy::headless(), declared).unwrap_err();

    assert_eq!(refusal.code, ErrorCode::PolicyDenied);
    assert_eq!(refusal.disposition, DeliverySemantics::not_delivered());
    let details = refusal.details.as_ref().unwrap();
    assert_eq!(details["foreground_effect"], serde_json::json!(true));
    assert_eq!(details["kind"], serde_json::json!("shows_menu"));
}

#[test]
fn a_headed_or_quiet_window_click_is_not_refused() {
    let declared = Some(DeclaredEffect {
        effect: Effect::FocusSteal,
        kind: "opens_popup",
    });

    assert!(require_no_foreground(InteractionPolicy::headed(), declared).is_ok());
    assert!(require_no_foreground(InteractionPolicy::headless(), None).is_ok());
}

#[test]
fn a_foreground_effect_on_an_ancestor_is_refused_unsent() {
    let reads = || [Ok(None), declared("opens_popup")];

    let refusal = require_clear(InteractionPolicy::headless(), reads()).unwrap_err();

    assert_eq!(refusal.code, ErrorCode::PolicyDenied);
    assert_eq!(refusal.disposition, DeliverySemantics::not_delivered());
    let details = refusal.details.as_ref().unwrap();
    assert_eq!(details["foreground_effect"], serde_json::json!(true));
    assert_eq!(details["kind"], serde_json::json!("opens_popup"));
    assert!(require_clear(InteractionPolicy::headed(), reads()).is_ok());
}

#[test]
fn an_unreadable_ancestor_is_refused_unsent_without_headed() {
    let reads = || {
        [Err(AdapterError::new(
            ErrorCode::ActionFailed,
            "unread parent",
        ))]
    };

    let refusal = require_clear(InteractionPolicy::headless(), reads()).unwrap_err();

    assert_eq!(refusal.code, ErrorCode::PolicyDenied);
    assert_eq!(refusal.disposition, DeliverySemantics::not_delivered());
    let details = refusal.details.as_ref().unwrap();
    assert_eq!(details["foreground_effect"], serde_json::json!(true));
    assert_eq!(details["kind"], serde_json::json!("opens_dialog"));
}

#[test]
fn a_single_hop_hit_still_climbs_real_ancestors_for_foreground_checks() {
    let window = node("/window");
    let chain = [node("/combo/button")];
    let parent_of = |el: &AtspiElement| {
        Ok(match el.path() {
            "/combo/button" => Some(node("/combo")),
            "/combo" => Some(node("/panel")),
            "/panel" => Some(node("/window")),
            _ => None,
        })
    };

    let targets = foreground_targets(&window, &chain, &node("/combo/button"), parent_of).unwrap();

    assert_eq!(paths(&targets), ["/combo/button", "/combo", "/panel"]);
}

#[test]
fn an_unverified_parent_before_the_window_fails_closed() {
    let window = node("/window");
    let chain = [node("/combo/button")];
    let broken = foreground_targets(&window, &chain, &node("/combo/button"), |el| {
        Ok(match el.path() {
            "/combo/button" => Some(node("/combo")),
            _ => None,
        })
    })
    .unwrap_err();
    assert_eq!(broken.code, ErrorCode::ActionFailed);

    let err = foreground_targets(&window, &chain, &node("/combo/button"), |_| {
        Err(AdapterError::new(ErrorCode::ActionFailed, "parent fault"))
    })
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::ActionFailed);
}

#[test]
fn scaled_x11_window_points_validate_in_listed_units_and_unscale_for_atspi() {
    let frame = Extents {
        x: 0,
        y: 0,
        width: 400,
        height: 300,
    };
    let listed = Some(Rect {
        x: 100.0,
        y: 200.0,
        width: 800.0,
        height: 600.0,
    });

    let mapped = logical_point(frame, listed, &Point { x: 600.0, y: 400.0 }).unwrap();
    assert_eq!(mapped, (300, 200));

    let outside = logical_point(frame, listed, &Point { x: 800.0, y: 100.0 }).unwrap_err();
    assert_eq!(outside.code, ErrorCode::InvalidArgs);

    let unscaled = logical_point(frame, None, &Point { x: 120.0, y: 80.0 }).unwrap();
    assert_eq!(unscaled, (120, 80));
}

fn rect(x: i32, y: i32, width: i32, height: i32) -> Extents {
    Extents {
        x,
        y,
        width,
        height,
    }
}

#[test]
fn a_qt_window_whose_window_extents_grow_by_its_origin_is_fitted_by_its_screen_size() {
    let listed = Some(Rect {
        x: 40.0,
        y: 69.0,
        width: 600.0,
        height: 900.0,
    });
    let screen = Some(rect(40, 69, 600, 900));
    for window in [
        rect(0, 0, 640, 969),
        rect(0, 0, 640, 930),
        rect(0, 0, 600, 900),
    ] {
        let point = Point { x: 300.0, y: 60.0 };
        let frame = logical_frame(window, screen);
        assert_eq!(logical_point(frame, listed, &point).unwrap(), (300, 60));
        assert_eq!(screen_origin(window, screen), Some((40, 69)));
    }
    let grown = logical_point(rect(0, 0, 640, 969), listed, &Point { x: 300.0, y: 60.0 });
    assert_eq!(grown.unwrap_err().code, ErrorCode::ActionNotSupported);
}
