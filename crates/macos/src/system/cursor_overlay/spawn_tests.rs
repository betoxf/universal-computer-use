use super::*;
use agent_desktop_core::Deadline;
use std::os::unix::net::UnixListener;

#[test]
fn travel_acknowledgement_obeys_remaining_budget() {
    let error = unacknowledged_failure(agent_desktop_core::CursorPhase::Travel);

    assert_eq!(
        error.message,
        "macOS cursor overlay did not confirm cursor arrival"
    );
}

#[test]
fn drag_requires_acknowledgement_before_tracking_is_considered_ready() {
    let error = unacknowledged_failure(agent_desktop_core::CursorPhase::Drag);

    assert_eq!(
        error.message,
        "macOS cursor overlay did not acknowledge the control"
    );
}

#[test]
fn effect_requires_acknowledgement_before_it_is_considered_delivered() {
    let error = unacknowledged_failure(agent_desktop_core::CursorPhase::Effect);

    assert_eq!(
        error.message,
        "macOS cursor overlay did not confirm cursor effect"
    );
}

fn unacknowledged_failure(phase: agent_desktop_core::CursorPhase) -> AdapterError {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::path::PathBuf::from(format!(
        "/tmp/ca-{}-{unique:x}-{phase:?}.sock",
        std::process::id()
    ));
    let result = std::panic::catch_unwind(|| {
        let listener = UnixListener::bind(&path).unwrap();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let receiver = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut payload = Vec::new();
            stream.read_to_end(&mut payload).unwrap();
            released.recv_timeout(Duration::from_secs(10)).is_ok()
        });
        let instruction = agent_desktop_core::CursorOverlayInstruction::new(
            agent_desktop_core::Point { x: 10.0, y: 20.0 },
            &agent_desktop_core::CursorOverlayConfig::enabled(None, 8).unwrap(),
            false,
        )
        .unwrap()
        .with_phase(phase);
        let control = CursorOverlayControl::present("run-budget".into(), instruction);
        let error = send_until(&path, &control, Deadline::after(30).unwrap())
            .expect_err("an unacknowledged control must fail");
        release.send(()).unwrap();
        assert!(
            receiver.join().unwrap(),
            "send_until must give up on its own deadline, not when the receiver lets go"
        );
        error
    });
    let _ = std::fs::remove_file(path);
    result.unwrap()
}

#[test]
fn a_foreign_image_is_refused_rather_than_reported_as_rendered() {
    for foreign in [
        "/usr/bin/true",
        "/opt/agent-desktop-darwin-x86",
        "/opt/agent-desktop-win32-x64",
        "/opt/agent-desktop-darwin-arm64.sha256",
        "/opt/agent-desktop-ffi",
    ] {
        let error = require_renderer_image(Path::new(foreign))
            .expect_err("a foreign image must not claim a renderer");
        assert_eq!(error.code, ErrorCode::PlatformNotSupported, "{foreign}");
    }
}

#[test]
fn an_enable_for_an_inactive_session_is_not_reported_as_rendered() {
    let session = "run-inactive".to_owned();
    let style = agent_desktop_core::CursorOverlayConfig::enabled(None, 6)
        .unwrap()
        .style()
        .clone();
    let error = inactive_session(&CursorOverlayControl::enable(session.clone(), style))
        .expect_err("an enable with nothing active must not claim a renderer");
    assert_eq!(error.code, ErrorCode::PlatformNotSupported);
    assert!(inactive_session(&CursorOverlayControl::hide(session.clone())).is_ok());
    assert!(inactive_session(&CursorOverlayControl::disable(session)).is_ok());
}

fn scratch_socket(tag: &str) -> std::path::PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::path::PathBuf::from(format!(
        "/tmp/ce-{}-{unique:x}-{tag}.sock",
        std::process::id()
    ))
}

fn enable_control() -> CursorOverlayControl {
    let style = agent_desktop_core::CursorOverlayConfig::enabled(None, 6)
        .unwrap()
        .style()
        .clone();
    CursorOverlayControl::enable("run-reenable".into(), style)
}

#[test]
fn a_re_enable_against_a_listener_that_is_not_our_image_is_not_rendered() {
    let path = scratch_socket("foreign");
    let listener = UnixListener::bind(&path).unwrap();
    let served = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.write_all(&[1]);
    });

    let error = send_until(&path, &enable_control(), Deadline::after(500).unwrap())
        .expect_err("a peer outside our image must not satisfy an enable");

    assert_eq!(error.code, ErrorCode::PlatformNotSupported);
    let _ = served.join();
    let _ = std::fs::remove_file(path);
}

#[test]
fn an_enable_exchange_succeeds_only_when_the_renderer_acknowledges() {
    let acknowledging = scratch_socket("acks");
    let silent = scratch_socket("silent");
    let listener = UnixListener::bind(&acknowledging).unwrap();
    let ack = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut payload = Vec::new();
        stream.read_to_end(&mut payload).unwrap();
        stream.write_all(&[1]).unwrap();
    });
    let quiet = UnixListener::bind(&silent).unwrap();
    let mute = thread::spawn(move || {
        let (mut stream, _) = quiet.accept().unwrap();
        let mut payload = Vec::new();
        stream.read_to_end(&mut payload).unwrap();
        thread::sleep(Duration::from_millis(400));
    });

    let acknowledged = exchange(
        UnixStream::connect(&acknowledging).unwrap(),
        &enable_control(),
        Deadline::after(1_000).unwrap(),
    );
    let unanswered = exchange(
        UnixStream::connect(&silent).unwrap(),
        &enable_control(),
        Deadline::after(150).unwrap(),
    );

    match &acknowledged {
        Ok(true) => {}
        other => panic!("the acknowledging peer must complete the exchange: {other:?}"),
    }
    assert!(unanswered.is_err());
    let _ = (ack.join(), mute.join());
    let _ = std::fs::remove_file(acknowledging);
    let _ = std::fs::remove_file(silent);
}
