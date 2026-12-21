use agent_desktop_core::{
    AdapterError, DeliverySemantics, ErrorCode, InteractionPolicy, MouseButton, Point, Rect,
};
use serde_json::json;

use super::{aim_from, click_step, is_wayland_pointer};
use crate::input::deliver::ensure_headed_click_policy;
use crate::input::keyboard::keymap::Keymap;
use crate::input::mouse::gesture::Gesture;
use crate::input::mouse::pointer_plan::plan_click;
use crate::input::physical::burst_gate::{BurstGate, split_at_move};
use crate::input::physical::xorg_world_tests::Xorg;
use crate::input::x11::seam_log_tests::{Recorded, deadline};
use crate::system::display::session_route::{Refusal, Route};

fn bounds() -> Rect {
    Rect {
        x: 100.0,
        y: 200.0,
        width: 40.0,
        height: 20.0,
    }
}

fn click_plans(at: Point, button: &MouseButton, count: u32) -> Vec<crate::input::plan::Plan> {
    let plan = plan_click(&Keymap::default(), at, button, count, &[]).unwrap();
    split_at_move(Gesture::clicks(vec![plan]).plans)
}

fn refusal(details: serde_json::Value) -> AdapterError {
    AdapterError::new(ErrorCode::ActionFailed, "receiver changed")
        .with_details(details)
        .with_disposition(DeliverySemantics::not_delivered())
}

#[test]
fn every_press_of_a_click_gesture_revalidates_the_receiver() {
    for count in [1u32, 2, 3] {
        for details in [
            json!({"check": "receives_events", "interceptor": {"role": "button", "name": "Cover", "bounds": null}}),
            json!({"kind": "pointer_hit_unproven", "hit_test": "unknown"}),
        ] {
            let plans = click_plans(Point { x: 1.0, y: 1.0 }, &MouseButton::Left, count);
            let bursts = plans.len();
            for allowed in 0..=bursts {
                let mut gate = BurstGate::new(&plans, None);
                let mut proofs = 0;
                let mut outcome = Ok(());
                for _ in 0..bursts {
                    outcome = gate.admit(deadline(30_000), |_, _| {
                        proofs += 1;
                        if proofs > allowed {
                            Err(refusal(details.clone()))
                        } else {
                            Ok(())
                        }
                    });
                    if outcome.is_err() {
                        break;
                    }
                }
                if allowed == bursts {
                    outcome.expect("every burst had a proven receiver");
                    continue;
                }
                let error = outcome.expect_err("receiver refusal stops the gesture");
                let observed = error.details.expect("refusal evidence");
                let delivered: u32 = plans[..allowed]
                    .iter()
                    .map(|plan| {
                        plan.steps
                            .iter()
                            .filter(|step| {
                                matches!(step, crate::input::step::Step::Button { down: true, .. })
                            })
                            .count() as u32
                    })
                    .sum();
                assert_eq!(observed["delivered_clicks"], delivered);
                assert_eq!(proofs, allowed + 1, "every burst is proven before it goes");
                for (key, value) in details.as_object().unwrap() {
                    assert_eq!(&observed[key], value);
                }
            }
        }
    }
}

#[test]
fn a_click_without_a_verified_point_is_aimed_at_the_centre_of_the_bounds() {
    let at = aim_from(None, Some(bounds())).unwrap();
    assert_eq!((at.x, at.y), (120.0, 210.0));
    let xorg = Xorg::start();
    let plans = click_plans(at, &MouseButton::Left, 1);
    xorg.logged
        .run(plans, &mut || Ok(()), deadline(10_000), None, None)
        .unwrap();
    let events = xorg.logged.events();
    assert!(events.contains(&Recorded::Move(120, 210)));
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, Recorded::Button(1, true)))
            .count(),
        1
    );
}

#[test]
fn a_verified_point_is_used_and_the_bounds_are_not_read() {
    let point = Point { x: 7.0, y: 9.0 };
    let at = aim_from(Some(&point), None).unwrap();
    assert_eq!((at.x, at.y), (7.0, 9.0));
    let xorg = Xorg::start();
    let plans = click_plans(at, &MouseButton::Right, 1);
    xorg.logged
        .run(plans, &mut || Ok(()), deadline(10_000), None, None)
        .unwrap();
    let events = xorg.logged.events();
    assert!(events.contains(&Recorded::Move(7, 9)));
    assert!(events.contains(&Recorded::Button(3, true)));
}

#[test]
fn a_verified_fractional_point_is_aimed_at_the_pixel_it_lands_on() {
    let at = aim_from(Some(&Point { x: 99.75, y: 175.5 }), None).unwrap();
    assert_eq!((at.x, at.y), (100.0, 176.0));
}

#[test]
fn bounds_that_cannot_be_established_refuse_with_no_event() {
    for bounds in [
        None,
        Some(Rect {
            x: 5.0,
            y: 5.0,
            width: 0.0,
            height: 10.0,
        }),
    ] {
        let error = aim_from(None, bounds).unwrap_err();
        assert_eq!(error.details.as_ref().unwrap()["check"], "geometry");
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    }
}

#[test]
fn focus_only_policy_denies_a_click() {
    let error = ensure_headed_click_policy(InteractionPolicy::focus_fallback()).unwrap_err();
    assert_eq!(error.code, ErrorCode::PolicyDenied);
    assert!(ensure_headed_click_policy(InteractionPolicy::headed()).is_ok());
}

#[test]
fn only_a_wayland_session_takes_the_surface_refusal_for_the_pointer() {
    assert!(is_wayland_pointer(&Route::Unavailable(
        Refusal::WaylandSession
    )));
    assert!(!is_wayland_pointer(&Route::X11(":0".into())));
    assert!(is_wayland_pointer(&Route::VirtualDevices));
    assert!(is_wayland_pointer(&Route::MutterRemoteDesktop));
}

#[test]
fn the_step_is_a_physical_unverified_click() {
    let step = click_step();
    assert_eq!(step.label(), "XTEST.click");
    assert_eq!(step.verified(), Some(false));
}

#[test]
fn a_clipped_sidebar_row_never_receives_a_click_outside_its_viewport() {
    use crate::tree::{Extents, element::ancestry::Ancestry, placement::Placement};

    let mut target = crate::tree::AtspiElement::new(":1.2", "/leaf", 7);
    target.set_ancestry(Ancestry::of(
        Some(target.clone()),
        Some(target.clone()),
        false,
    ));
    for viewport_height in [105, 99] {
        for point in [None, Some(Point { x: 120.0, y: 210.0 })] {
            let placed = Placement {
                x11: Some(crate::system::x11::protocol::WindowX11State {
                    client_origin: (100, 100),
                    client_id: 7,
                    shadow: (0, 0, 0, 0),
                    hidden: false,
                }),
                transform: Some(crate::tree::placement::transform::Transform::at_for_test(
                    4,
                    (100, 100),
                    crate::tree::placement::transform::Space::Window,
                )),
                node: Some(Extents {
                    x: 0,
                    y: 100,
                    width: 40,
                    height: 20,
                }),
                frame: Some(Extents {
                    x: 0,
                    y: 0,
                    width: 500,
                    height: 500,
                }),
                container: Some(Extents {
                    x: 0,
                    y: 0,
                    width: 200,
                    height: viewport_height,
                }),
                ..Placement::default()
            };
            let at = aim_from(point.as_ref(), Some(bounds())).unwrap();
            let error = crate::input::physical::physical_aim::validate(
                &at,
                &placed,
                target.scroll_container().is_some(),
            )
            .unwrap_err();
            assert_eq!(error.code, ErrorCode::StaleRef);
            assert_eq!(error.details.unwrap()["kind"], "pointer_target_not_visible");

            if viewport_height == 105 {
                crate::input::physical::physical_aim::validate(
                    &Point { x: 120.0, y: 202.0 },
                    &placed,
                    target.scroll_container().is_some(),
                )
                .unwrap();
            }
        }
    }
}
