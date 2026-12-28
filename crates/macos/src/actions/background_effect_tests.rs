use agent_desktop_core::{
    Action, AdapterError, DeclaredEffect, DeliverySemantics, Effect, ErrorCode, InteractionPolicy,
};

use crate::tree::shell_surface::StatusItemPlacement;

use super::{
    PressTarget, action_effect, authorize_press_fallback, placement_shows_surface, require,
};

fn target(role: &str, label: &str) -> Option<PressTarget> {
    Some(PressTarget {
        role: Some(role.into()),
        labels: vec![label.into()],
        in_popover: false,
        status_item: false,
    })
}

#[test]
fn headless_refuses_a_click_on_a_button_a_popover_holds() {
    let in_popover = || {
        Some(PressTarget {
            in_popover: true,
            ..target("AXButton", "AirDrop")?
        })
    };
    assert_eq!(
        action_effect(&Action::Click, in_popover),
        Some("popover_command")
    );
    assert_eq!(action_effect(&Action::Toggle, in_popover), None);
    assert_eq!(
        action_effect(&Action::Click, || target("AXButton", "Share")),
        None
    );
}

#[test]
fn headless_refuses_what_the_user_would_see_and_delivers_the_rest() {
    let effect = |action: Action, read: Option<PressTarget>| action_effect(&action, || read);
    for role in ["AXPopUpButton", "AXMenuButton", "AXComboBox"] {
        assert_eq!(
            effect(Action::Click, target(role, "View")),
            Some("shows_menu")
        );
        assert_eq!(
            effect(Action::Expand, target(role, "View")),
            Some("shows_menu")
        );
    }
    for label in [
        "New Calendar Subscription\u{2026}",
        "Save As...",
        "Export\u{2026} ",
    ] {
        for action in [
            Action::Click,
            Action::Toggle,
            Action::Check,
            Action::Uncheck,
        ] {
            assert_eq!(
                effect(action, target("AXMenuItem", label)),
                Some("opens_dialog")
            );
        }
    }
    assert_eq!(effect(Action::Click, None), Some("opens_dialog"));
    assert_eq!(
        action_effect(&Action::RightClick, || panic!("known from the action")),
        Some("shows_menu")
    );
    for role in ["AXButton", "AXRadioButton", "AXMenuBarItem", "AXMenuItem"] {
        assert_eq!(effect(Action::Click, target(role, "Week")), None, "{role}");
    }
    for action in [Action::SetFocus, Action::Clear, Action::ScrollTo] {
        assert_eq!(action_effect(&action, || panic!("never read")), None);
    }
}

#[test]
fn a_press_on_a_status_item_shows_the_surface_it_anchors() {
    let status_item = || {
        Some(PressTarget {
            status_item: true,
            ..target("AXMenuBarItem", "Tue 10:41").unwrap()
        })
    };
    for (label, action) in [
        ("click", Action::Click),
        ("expand", Action::Expand),
        ("toggle", Action::Toggle),
        ("check", Action::Check),
        ("uncheck", Action::Uncheck),
    ] {
        assert_eq!(
            action_effect(&action, status_item),
            Some("shows_menu"),
            "{label}"
        );
    }
    assert_eq!(
        action_effect(&Action::Click, || target("AXMenuItem", "Show Wi-Fi")),
        None,
        "an item of an application's own menu runs its command and shows nothing"
    );
}

#[test]
fn an_unreadable_status_item_placement_counts_as_a_surface() {
    assert!(placement_shows_surface(Ok(Some(
        StatusItemPlacement::Direct
    ))));
    assert!(placement_shows_surface(Ok(Some(
        StatusItemPlacement::Grouped
    ))));
    assert!(!placement_shows_surface(Ok(None)));
    assert!(
        placement_shows_surface(Err(AdapterError::timeout("the extras bar did not answer"))),
        "an unreadable placement is never read as no"
    );
}

#[test]
fn a_headless_press_fallback_requires_a_caller_that_keeps_the_front() {
    let declared = |kind| {
        Some(DeclaredEffect {
            effect: Effect::FocusSteal,
            kind,
        })
    };
    for kind in ["shows_menu", "opens_dialog", "popover_command"] {
        let result = authorize_press_fallback(InteractionPolicy::headless(), declared(kind));
        if cfg!(feature = "ucu") {
            assert!(result.is_ok(), "{kind}");
            continue;
        }
        let refusal = result.unwrap_err();
        assert_eq!(refusal.code, ErrorCode::PolicyDenied);
        assert_eq!(refusal.disposition, DeliverySemantics::not_delivered());
        let details = refusal.details.expect("details");
        assert_eq!(details["kind"], kind);
        assert_eq!(details["check"], "foreground");
        assert_eq!(details["foreground_effect"], true);
        assert_eq!(details["mechanisms"], serde_json::json!(["AXPress"]));
    }
    let result = authorize_press_fallback(InteractionPolicy::headless(), None);
    if cfg!(feature = "ucu") {
        assert!(result.is_ok());
        return;
    }
    let activation = result.unwrap_err();
    assert_eq!(activation.code, ErrorCode::PolicyDenied);
    assert_eq!(activation.disposition, DeliverySemantics::not_delivered());
    let details = activation.details.expect("details");
    assert_eq!(details["kind"], "activates_item");
    assert_eq!(details["check"], "foreground");
    assert_eq!(details["mechanisms"], serde_json::json!(["AXPress"]));
}

#[test]
fn a_policy_that_may_take_the_foreground_sends_the_press_fallback() {
    for policy in [
        InteractionPolicy::headed(),
        InteractionPolicy::focus_fallback(),
    ] {
        assert!(authorize_press_fallback(policy, None).is_ok(), "{policy:?}");
        assert!(
            authorize_press_fallback(
                policy,
                Some(DeclaredEffect {
                    effect: Effect::FocusSteal,
                    kind: "shows_menu",
                })
            )
            .is_ok(),
            "{policy:?}"
        );
    }
}

#[test]
fn a_refusal_is_policy_denied_not_delivered_and_names_its_kind() {
    for (effect, kind) in [
        (Effect::FocusSteal, "shows_menu"),
        (Effect::CursorMove, "physical_input"),
    ] {
        let refusal = require(InteractionPolicy::headless(), effect, "select", kind).unwrap_err();
        assert_eq!(refusal.code, ErrorCode::PolicyDenied);
        assert_eq!(refusal.disposition, DeliverySemantics::not_delivered());
        let details = refusal.details.as_ref().unwrap();
        assert_eq!(details["foreground_effect"], serde_json::json!(true));
        assert_eq!(details["kind"], serde_json::json!(kind));
        assert_eq!(details["effect"], serde_json::json!(effect));
        assert!(require(InteractionPolicy::headed(), effect, "select", kind).is_ok());
    }
    let focus_only = InteractionPolicy::focus_fallback();
    assert!(require(focus_only, Effect::FocusSteal, "select", "shows_menu").is_ok());
    assert!(require(focus_only, Effect::CursorMove, "select", "physical_input").is_err());
}
