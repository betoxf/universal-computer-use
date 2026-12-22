use super::*;
use ForegroundEffect::{OpensDialog, OpensPopup, ShowsMenu};
use agent_desktop_core::Effect;
use std::cell::Cell;
use uiautomation::types::ControlType;

fn target(control_type: ControlType, name: Option<&str>) -> PressTarget {
    PressTarget {
        control_type: PropertyOutcome::Known(PropertyValue::Number(control_type as i32)),
        name: name.map_or(PropertyOutcome::Absent, |name| {
            PropertyOutcome::Known(PropertyValue::Text(name.to_owned()))
        }),
        expands: PropertyOutcome::Known(PropertyValue::Flag(false)),
        dialog: PropertyOutcome::Known(PropertyValue::Flag(false)),
    }
}

fn unread() -> PressTarget {
    PressTarget {
        control_type: PropertyOutcome::Unknown,
        name: PropertyOutcome::Unknown,
        expands: PropertyOutcome::Unknown,
        dialog: PropertyOutcome::Unknown,
    }
}

#[test]
fn a_press_declares_the_effect_its_control_takes() {
    let cases = [
        (
            Action::Click,
            target(ControlType::MenuBar, None),
            Some(ShowsMenu),
        ),
        (
            Action::Click,
            target(ControlType::Menu, None),
            Some(ShowsMenu),
        ),
        (
            Action::Select("File".into()),
            target(ControlType::MenuItem, Some("File")),
            Some(ShowsMenu),
        ),
        (
            Action::Click,
            target(ControlType::ComboBox, None),
            Some(OpensPopup),
        ),
        (
            Action::Expand,
            target(ControlType::SplitButton, None),
            Some(OpensPopup),
        ),
        (
            Action::Click,
            PressTarget {
                expands: PropertyOutcome::Known(PropertyValue::Flag(true)),
                ..target(ControlType::Button, Some("Options"))
            },
            Some(OpensPopup),
        ),
        (
            Action::Click,
            PressTarget {
                expands: PropertyOutcome::Known(PropertyValue::Flag(true)),
                ..target(ControlType::TreeItem, Some("Folder"))
            },
            None,
        ),
        (
            Action::Expand,
            PressTarget {
                expands: PropertyOutcome::Known(PropertyValue::Flag(true)),
                ..target(ControlType::TreeItem, Some("Folder"))
            },
            None,
        ),
        (
            Action::Select("two".into()),
            target(ControlType::ComboBox, Some("two")),
            None,
        ),
        (
            Action::Click,
            target(ControlType::Button, Some("Save")),
            None,
        ),
        (Action::RightClick, unread(), Some(ShowsMenu)),
        (Action::TypeText("hello".into()), unread(), None),
        (Action::ScrollTo, unread(), None),
    ];

    for (action, target, expected) in cases {
        assert_eq!(press_effect(&action, &target), expected, "{action:?}");
    }
}

#[test]
fn an_ellipsis_label_may_open_a_dialog() {
    for name in ["Print...", "Print\u{2026}"] {
        let button = target(ControlType::Button, Some(name));
        assert_eq!(
            press_effect(&Action::Click, &button),
            Some(OpensDialog),
            "{name:?}"
        );
        assert_eq!(
            press_effect(&Action::Toggle, &button),
            Some(OpensDialog),
            "{name:?}"
        );
        assert_eq!(press_effect(&Action::Expand, &button), None, "{name:?}");
        assert_eq!(press_effect(&Action::Select(name.into()), &button), None);
    }
}

#[test]
fn an_unread_property_counts_as_one_that_may_open_a_dialog() {
    let button = target(ControlType::Button, Some("Save"));
    for unread in [
        PressTarget {
            control_type: PropertyOutcome::Unknown,
            ..button.clone()
        },
        PressTarget {
            name: PropertyOutcome::Unknown,
            ..button.clone()
        },
        PressTarget {
            expands: PropertyOutcome::Unknown,
            ..button.clone()
        },
        PressTarget {
            dialog: PropertyOutcome::Unknown,
            ..button.clone()
        },
        PressTarget {
            name: PropertyOutcome::Oversize(4096),
            ..button.clone()
        },
    ] {
        assert_eq!(
            press_effect(&Action::Click, &unread),
            Some(OpensDialog),
            "{unread:?}"
        );
    }

    let absent = PressTarget {
        name: PropertyOutcome::Absent,
        expands: PropertyOutcome::Absent,
        dialog: PropertyOutcome::Absent,
        ..target(ControlType::Button, None)
    };
    assert_eq!(press_effect(&Action::Click, &absent), None);
    let untyped = PressTarget {
        control_type: PropertyOutcome::Absent,
        ..absent
    };
    assert_eq!(press_effect(&Action::Click, &untyped), Some(OpensDialog));
}

#[derive(Clone, Copy)]
enum Step {
    Up,
    End,
    Lost,
}

fn walk(nodes: &[PressTarget], steps: &[Step]) -> Option<ForegroundEffect> {
    chain_effect(
        &Action::Click,
        0,
        |index| nodes[*index].clone(),
        |index| match steps[*index] {
            Step::Up => Climb::Inside(index + 1),
            Step::End => Climb::Boundary,
            Step::Lost => Climb::Unknown,
        },
        || false,
    )
}

#[test]
fn a_chain_reads_the_hit_and_every_ancestor_up_to_the_window() {
    let nodes = [
        target(ControlType::Button, Some("File")),
        target(ControlType::Pane, None),
        target(ControlType::MenuItem, Some("File")),
    ];

    assert_eq!(
        walk(&nodes, &[Step::Up, Step::Up, Step::End]),
        Some(ShowsMenu)
    );
    assert_eq!(walk(&nodes, &[Step::End, Step::End]), None);

    let unreadable = walk(&nodes, &[Step::Lost]);
    assert_eq!(unreadable, Some(OpensDialog));
}

#[test]
fn a_chain_that_leaves_the_verified_window_before_it_ends_is_unproven() {
    let deep = vec![target(ControlType::Button, Some("Save")); ANCESTOR_LIMIT + 1];
    assert_eq!(
        walk(&deep, &[Step::Up; ANCESTOR_LIMIT + 1]),
        Some(OpensDialog)
    );

    let window = WindowScope { hwnd: 700, pid: 4 };
    let nodes = [
        target(ControlType::Button, Some("Save")),
        target(ControlType::Pane, None),
    ];
    let foreign = [Some((0, 4)), Some((0, 9))];
    let climb = |identities: [Option<(isize, u32)>; 2], parent: [Option<usize>; 2]| {
        chain_effect(
            &Action::Click,
            0,
            |index| nodes[*index].clone(),
            |index| chain_step(window_step(identities[*index], window), parent[*index]),
            || false,
        )
    };

    assert_eq!(climb(foreign, [Some(1), None]), Some(OpensDialog));
    assert_eq!(climb([Some((0, 4)), None], [None, None]), Some(OpensDialog));
    assert_eq!(window_step(Some((700, 4)), window), WindowStep::Boundary);
    assert_eq!(window_step(None, window), WindowStep::Unknown);
}

#[test]
fn a_window_boundary_and_a_spent_budget_both_end_the_walk() {
    let reads = Cell::new(0);
    let read = |_: &usize| {
        reads.set(reads.get() + 1);
        target(ControlType::Button, Some("Save"))
    };

    assert_eq!(
        chain_effect(&Action::Click, 0, read, |_| Climb::Boundary, || false),
        None
    );
    assert_eq!(reads.get(), 1);
    assert_eq!(
        chain_effect(&Action::Click, 0, read, |_| Climb::Boundary, || true),
        Some(OpensDialog)
    );
    assert_eq!(reads.get(), 1);
}

#[test]
fn a_policy_that_allows_focus_steal_declares_nothing_and_reads_nothing() {
    let reads = Cell::new(0);
    let read = || {
        reads.set(reads.get() + 1);
        Some(OpensDialog)
    };

    assert!(declared_under(InteractionPolicy::headed(), read).is_none());
    assert_eq!(reads.get(), 0);

    let declared = declared_under(InteractionPolicy::headless(), read).expect("declared headless");
    assert_eq!(declared.effect, Effect::FocusSteal);
    assert_eq!(declared.kind, OPENS_DIALOG);
    assert_eq!(reads.get(), 1);
}
