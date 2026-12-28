use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use agent_desktop_core::{Deadline, ErrorCode};
use wayland_client::backend::ObjectId;

use super::super::wayland_registry::open_stream;
use super::*;
use crate::system::test_support::headless_session::HeadlessSession;
use crate::system::test_support::wayland_wire::{
    bindings, callback_done, event, first_round, read_until_sync, request_target, send,
    spawn_compositor, string_arg, sync_callback, words,
};

const MANAGER_GET_XDG_OUTPUT: u32 = 1;

fn deadline(millis: u64) -> Deadline {
    Deadline::after(millis).expect("a deadline builds")
}

fn read_over(stream: UnixStream, deadline: Deadline) -> Result<Option<OutputLayout>, AdapterError> {
    match open_stream::<State>(stream) {
        Some(link) => read_layout(link, deadline),
        None => Ok(None),
    }
}

fn output_events(output: u32) -> Vec<u8> {
    let mut geometry = words(&[0, 0, 600, 340, 0]);
    geometry.extend(string_arg("Acme"));
    geometry.extend(string_arg("Panel"));
    geometry.extend(words(&[1]));
    let mut events = event(output, 0, &geometry);
    events.extend(event(output, 1, &words(&[0x1, 3840, 2160, 60000])));
    events.extend(event(output, 3, &words(&[2])));
    events.extend(event(output, 4, &string_arg("DP-9")));
    events.extend(event(output, 2, &[]));
    events
}

fn logical_events(xdg_output: u32) -> Vec<u8> {
    let mut events = event(xdg_output, 0, &words(&[100, 50]));
    events.extend(event(xdg_output, 1, &words(&[1080, 1920])));
    events.extend(event(xdg_output, 3, &string_arg("DP-9")));
    events
}

fn serve_one_output(stream: &mut UnixStream, with_logical: bool) {
    let mut globals = vec![(1, "wl_output", 4)];
    if with_logical {
        globals.push((2, "zxdg_output_manager_v1", 3));
    }
    first_round(stream, &globals);
    let requests = read_until_sync(stream);
    let binds = bindings(&requests);
    let output = binds
        .iter()
        .find(|bind| bind.name == 1)
        .expect("output bind");
    let mut reply = output_events(output.id);
    if let Some(manager) = binds.iter().find(|bind| bind.name == 2) {
        let xdg = request_target(&requests, manager.id, MANAGER_GET_XDG_OUTPUT);
        reply.extend(logical_events(xdg));
    }
    reply.extend(callback_done(sync_callback(&requests)));
    send(stream, &reply);
}

#[test]
fn a_silent_compositor_is_the_silent_cause_at_the_deadline() {
    let (client, _compositor) = UnixStream::pair().expect("a socket pair");
    let started = Instant::now();
    let error = read_over(client, deadline(200)).expect_err("a silent compositor times out");
    assert_eq!(error.code, ErrorCode::Timeout);
    assert!(started.elapsed() >= Duration::from_millis(150));
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn a_compositor_that_stalls_in_the_second_round_times_out() {
    let (client, compositor) = UnixStream::pair().expect("a socket pair");
    let handle = spawn_compositor(compositor, |stream| {
        first_round(
            stream,
            &[(1, "wl_output", 4), (2, "zxdg_output_manager_v1", 3)],
        );
        read_until_sync(stream);
    });
    let error = read_over(client, deadline(300)).expect_err("a stalled second round times out");
    let _compositor = handle.join().expect("the compositor thread ends");
    assert_eq!(error.code, ErrorCode::Timeout);
}

#[test]
fn a_compositor_that_hangs_up_or_has_no_output_is_no_answer() {
    let (client, compositor) = UnixStream::pair().expect("a socket pair");
    drop(compositor);
    assert_eq!(read_over(client, deadline(2_000)).expect("no error"), None);

    let (client, compositor) = UnixStream::pair().expect("a socket pair");
    let handle = spawn_compositor(compositor, |stream| {
        first_round(stream, &[(2, "zxdg_output_manager_v1", 3)]);
    });
    assert_eq!(read_over(client, deadline(2_000)).expect("no error"), None);
    handle.join().expect("the compositor thread ends");
}

#[test]
fn a_full_exchange_yields_the_logical_rectangle_scale_and_transform() {
    let (client, compositor) = UnixStream::pair().expect("a socket pair");
    let handle = spawn_compositor(compositor, |stream| serve_one_output(stream, true));
    let layout = read_over(client, deadline(5_000))
        .expect("the exchange completes")
        .expect("one output is reported");
    handle.join().expect("the compositor thread ends");
    assert!(layout.positioned);
    let [output] = layout.outputs.as_slice() else {
        panic!("one output was advertised: {layout:?}")
    };
    assert_eq!((output.x, output.y), (100, 50));
    assert_eq!((output.width, output.height), (1080, 1920));
    assert!((output.scale - 2.0).abs() < 1e-9);
    assert_eq!(output.transform, 1);
    assert_eq!(output.name, "DP-9");
}

#[test]
fn without_xdg_output_the_layout_is_unpositioned_and_no_point_maps() {
    let (client, compositor) = UnixStream::pair().expect("a socket pair");
    let handle = spawn_compositor(compositor, |stream| serve_one_output(stream, false));
    let layout = read_over(client, deadline(5_000))
        .expect("the exchange completes")
        .expect("the wl_output fallback is reported");
    handle.join().expect("the compositor thread ends");
    assert!(!layout.positioned);
    assert_eq!(layout.outputs.len(), 1);
    assert_eq!(layout.output_at(0, 0), Err(PointError::MappingUnavailable));
}

fn raw(position: Option<(i32, i32)>, size: Option<(i32, i32)>) -> RawOutput {
    RawOutput {
        global: 7,
        position,
        size,
        integer_scale: 1,
        ..RawOutput::default()
    }
}

fn info(raw: &RawOutput) -> OutputInfo {
    output_info(raw, &[], true).expect("a positioned output")
}

#[test]
fn scale_comes_from_the_mode_over_the_logical_width() {
    let mut fractional = raw(Some((0, 0)), Some((1280, 800)));
    fractional.mode = Some((1920, 1200));
    assert!((info(&fractional).scale - 1.5).abs() < 1e-9);
    fractional.transform = 1;
    fractional.size = Some((800, 1280));
    assert!((info(&fractional).scale - 1.5).abs() < 1e-9);
}

#[test]
fn scale_falls_back_to_the_integer_scale_then_one() {
    let mut bare = raw(Some((0, 0)), Some((100, 100)));
    bare.integer_scale = 2;
    assert!((info(&bare).scale - 2.0).abs() < 1e-9);
    bare.integer_scale = 0;
    assert!((info(&bare).scale - 1.0).abs() < 1e-9);
}

#[test]
fn the_output_manager_head_overrides_the_derived_scale_and_transform() {
    let mut output = raw(Some((0, 0)), Some((1280, 720)));
    output.mode = Some((1920, 1080));
    output.names[0] = Some("DP-1".into());
    let head = |name: &str, enabled: bool| Head {
        name: Some(name.into()),
        enabled,
        scale: Some(1.25),
        transform: Some(2),
    };
    let heads = [
        (ObjectId::null(), head("DP-2", true)),
        (ObjectId::null(), head("DP-1", false)),
    ];
    let unmatched = output_info(&output, &heads, true).expect("an output");
    assert!((unmatched.scale - 1.5).abs() < 1e-9);
    assert_eq!(unmatched.transform, 0);
    let heads = [(ObjectId::null(), head("DP-1", true))];
    let matched = output_info(&output, &heads, true).expect("an output");
    assert!((matched.scale - 1.25).abs() < 1e-9);
    assert_eq!(matched.transform, 2);
}

#[test]
fn name_prefers_xdg_then_wl_output_then_the_global() {
    let mut named = raw(Some((0, 0)), Some((100, 100)));
    named.names = [Some("xdg".into()), Some("wl".into())];
    assert_eq!(info(&named).name, "xdg");
    named.names[0] = None;
    assert_eq!(info(&named).name, "wl");
    named.names[1] = Some(String::new());
    assert_eq!(info(&named).name, "wl-output-7");
}

#[test]
fn positioned_outputs_without_a_logical_size_are_dropped() {
    for output in [
        raw(Some((0, 0)), None),
        raw(None, Some((100, 100))),
        raw(Some((0, 0)), Some((0, 100))),
    ] {
        assert_eq!(output_info(&output, &[], true), None);
    }
}

fn two_outputs() -> OutputLayout {
    let make = |name: &str, x, width, scale| OutputInfo {
        name: name.into(),
        x,
        y: 0,
        width,
        height: 720,
        scale,
        transform: 0,
    };
    OutputLayout {
        outputs: vec![make("right", 0, 1920, 1.0), make("left", -1280, 1280, 1.5)],
        positioned: true,
    }
}

#[test]
fn a_desktop_point_names_the_output_across_a_negative_origin_and_unequal_scales() {
    let layout = two_outputs();
    let at = |x, y| {
        layout
            .output_at(x, y)
            .map(|output| (output.name.as_str(), output.scale))
    };
    assert_eq!(at(-1280, 0), Ok(("left", 1.5)));
    assert_eq!(at(-1, 719), Ok(("left", 1.5)));
    assert_eq!(at(0, 0), Ok(("right", 1.0)));
    assert_eq!(at(1919, 400), Ok(("right", 1.0)));
    assert_eq!(at(1920, 0), Err(PointError::OutsideEveryOutput));
    assert_eq!(at(-1281, 0), Err(PointError::OutsideEveryOutput));
    assert_eq!(at(0, 720), Err(PointError::OutsideEveryOutput));
}

#[test]
#[ignore = "needs a headless wlroots compositor; run with --ignored in the wl lab"]
fn a_real_session_reports_two_outputs_with_a_clockwise_turn_as_the_counter_clockwise_wire_value() {
    assert!(
        HeadlessSession::available(),
        "the lab image has the compositor"
    );
    let session = HeadlessSession::start();
    session.command("create_output");
    session.command("output HEADLESS-1 pos 0 0 scale 1");
    session.command("output HEADLESS-2 pos -1920 0 scale 1.5 transform 90");
    let stream = UnixStream::connect(session.socket()).expect("the session accepts");
    let layout = read_over(stream, deadline(5_000))
        .expect("the compositor answers")
        .expect("a layout");
    assert!(layout.positioned);
    let by_name = |name: &str| {
        layout
            .outputs
            .iter()
            .find(|output| output.name == name)
            .unwrap_or_else(|| panic!("{name} is advertised: {layout:?}"))
    };
    let right = by_name("HEADLESS-1");
    let left = by_name("HEADLESS-2");
    assert_eq!((right.x, right.y), (0, 0));
    assert!((right.scale - 1.0).abs() < 1e-9);
    assert_eq!(right.transform, 0);
    assert_eq!((left.x, left.y), (-1920, 0));
    assert!((left.scale - 1.5).abs() < 1e-9);
    assert_eq!(left.transform, 3);
    assert!(left.height > left.width);
    let inside_left = layout
        .output_at(-1900, 10)
        .expect("a point on the left output");
    assert_eq!(inside_left.name, "HEADLESS-2");
    let inside_right = layout
        .output_at(10, 10)
        .expect("a point on the right output");
    assert_eq!(inside_right.name, "HEADLESS-1");
    assert_eq!(
        layout.output_at(-10, 10),
        Err(PointError::OutsideEveryOutput)
    );
}
