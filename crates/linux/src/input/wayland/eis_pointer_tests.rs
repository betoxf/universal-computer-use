use std::time::Duration;

use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, ErrorCode};

use super::*;
use crate::input::deliver::Delivery;
use crate::input::wayland::edge_send::{Batch, send_batches_over};
use crate::input::wayland::eis::{Area, locate};
use crate::input::wayland::eis_peer::{Script, serve};

fn live() -> Deadline {
    Deadline::after(10_000).expect("a deadline")
}

fn details(error: &AdapterError) -> &serde_json::Value {
    error.details.as_ref().expect("delivery details")
}

fn moved(name: &str, edge: Edge) -> (Result<Delivery, AdapterError>, std::sync::Arc<Script>) {
    let (route, script) = serve(name, false);
    let batch = Batch::of(vec![edge], Duration::ZERO);
    let result = send_batches_over(
        &route,
        &SinkNeed::default(),
        &[batch],
        &mut || Ok(()),
        live(),
    );
    (result, script)
}

fn on(output: &str, x: f64, y: f64) -> Edge {
    Edge::MotionAbsolute {
        output: output.to_owned(),
        x,
        y,
    }
}

#[test]
fn a_position_local_to_an_output_is_sent_in_the_space_of_every_region() {
    let (result, script) = moved("on_output", on("DP-2", 100.0, 50.0));
    result.unwrap();
    assert_eq!(script.calls(), ["absolute:2020:50", "Close"]);
}

#[test]
fn a_position_outside_the_region_of_its_output_is_refused_before_anything_is_sent() {
    for edge in [
        on("DP-2", 1500.0, 50.0),
        on("DP-2", -1.0, 0.0),
        on("HDMI-9", 1.0, 1.0),
    ] {
        let (result, script) = moved("outside", edge);
        let error = result.unwrap_err();
        assert_eq!(error.code, ErrorCode::ActionNotSupported);
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
        assert_eq!(script.calls(), ["Close"]);
    }
}

#[test]
fn a_scroll_edge_is_sent_as_a_scroll() {
    let (result, script) = moved("scroll", Edge::Axis { dx: 0.0, dy: -1.0 });
    result.unwrap();
    assert_eq!(script.calls(), ["scroll:0:-15", "Close"]);
}

fn area(x: u32, width: u32, mapping: Option<&str>) -> Area {
    Area {
        x,
        y: 0,
        width,
        height: 800,
        mapping: mapping.map(str::to_owned),
    }
}

#[test]
fn locate_names_the_region_by_output_and_takes_a_lone_unnamed_region_only_for_a_sole_output() {
    let named = [area(0, 1280, Some("A")), area(1280, 1280, Some("B"))];
    assert_eq!(locate(&named, "B", None, 10.0, 5.0), Some((1290.0, 5.0)));
    assert_eq!(locate(&named, "C", None, 10.0, 5.0), None);
    let lone = [area(0, 1280, None)];
    let sole = Some((1280, 800));
    assert_eq!(locate(&lone, "Meta-0", sole, 10.0, 5.0), Some((10.0, 5.0)));
    assert_eq!(locate(&lone, "Meta-0", None, 10.0, 5.0), None);
    assert_eq!(locate(&lone, "Meta-1", Some((640, 800)), 10.0, 5.0), None);
    let unnamed_pair = [area(0, 1280, None), area(1280, 1280, None)];
    assert_eq!(locate(&unnamed_pair, "Meta-1", sole, 10.0, 5.0), None);
}

fn on_lone_region(
    name: &str,
    sole: Option<(u32, u32)>,
) -> (Result<Delivery, AdapterError>, std::sync::Arc<Script>) {
    let (route, script) = serve(name, false);
    script.with_regions(vec![area(0, 1280, None)]);
    let need = SinkNeed {
        sole_output_size: sole,
        ..SinkNeed::default()
    };
    let batch = Batch::of(vec![on("Meta-0", 100.0, 50.0)], Duration::ZERO);
    let result = send_batches_over(&route, &need, &[batch], &mut || Ok(()), live());
    (result, script)
}

#[test]
fn a_device_with_one_unnamed_region_serves_the_only_output() {
    let (result, script) = on_lone_region("lone", Some((1280, 800)));
    result.unwrap();
    assert_eq!(script.calls(), ["absolute:100:50", "Close"]);
}

#[test]
fn a_device_with_one_unnamed_region_refuses_a_layout_of_several_outputs() {
    let (result, script) = on_lone_region("lone_many", None);
    let error = result.unwrap_err();
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert_eq!(details(&error)["cause"], "display_mapping");
    assert_eq!(script.calls(), ["Close"]);
}

#[test]
fn a_partial_grant_is_refused_and_never_connects() {
    use crate::input::wayland::eis::{KEYBOARD, StartAnswer};
    use crate::input::wayland::eis_session::{Opening, Reply, Request};
    let (mut opening, mut req) = Opening::restoring(Some("tok_1"));
    let mut replies = vec![
        Reply::Looked(true),
        Reply::Created,
        Reply::Selected,
        Reply::Started(StartAnswer::Granted {
            devices: KEYBOARD,
            restore_token: Some("tok_1".into()),
        }),
        Reply::Closed,
    ]
    .into_iter();
    let mut connected = false;
    loop {
        match req {
            Request::Finish(done) => {
                assert!(!connected);
                let error = done.expect_err("partial grant is refused");
                assert_eq!(error.code, ErrorCode::PermDenied);
                assert_eq!(
                    error.details.unwrap()["kind"],
                    "remote_desktop_device_omitted"
                );
                break;
            }
            Request::Connect => {
                connected = true;
                req = opening.step(replies.next().unwrap());
            }
            _ => req = opening.step(replies.next().unwrap()),
        }
    }
}

#[test]
fn pointer_capabilities_track_readiness_independently() {
    use crate::input::wayland::eis::{
        CAP_ALL, CAP_BUTTON, CAP_POINTER, CAP_POINTER_ABSOLUTE, Emit, LinkEvent, WANTED,
    };
    use crate::input::wayland::eis_session::{Delivery, Reply, Request};
    let mut delivery = Delivery::new(WANTED);
    let abs = Emit::Absolute {
        output: "DP-1".into(),
        sole: None,
        x: 10.0,
        y: 20.0,
    };
    let mut req = delivery.send(abs);
    assert!(matches!(req, Request::Poll { blocking: true }));
    req = delivery.step(Reply::Events(vec![LinkEvent::Resumed(
        CAP_BUTTON | CAP_POINTER,
    )]));
    assert!(matches!(req, Request::Poll { blocking: true }));
    req = delivery.step(Reply::Events(vec![LinkEvent::Resumed(
        CAP_POINTER_ABSOLUTE,
    )]));
    assert!(matches!(req, Request::Emit(_)));
    assert!(matches!(
        delivery.step(Reply::Emitted),
        Request::Finish(Ok(_))
    ));

    let mut d2 = Delivery::new(WANTED);
    let _ = d2.send(Emit::Button {
        code: 272,
        down: true,
    });
    assert!(matches!(
        d2.step(Reply::Events(vec![LinkEvent::Resumed(CAP_ALL)])),
        Request::Emit(_)
    ));
    assert!(matches!(d2.step(Reply::Emitted), Request::Finish(Ok(_))));
    let _ = d2.send(Emit::Button {
        code: 272,
        down: false,
    });
    assert!(matches!(
        d2.step(Reply::Events(vec![LinkEvent::Paused(CAP_POINTER)])),
        Request::Emit(_)
    ));
    assert!(matches!(d2.step(Reply::Emitted), Request::Finish(Ok(_))));
}
