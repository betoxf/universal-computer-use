use super::*;
use agent_desktop_core::ErrorCode;
use std::io::ErrorKind;

#[test]
fn session_bus_errors_keep_their_platform_and_retry_meaning() {
    let refused = zbus::Error::InputOutput(std::sync::Arc::new(std::io::Error::from(
        ErrorKind::NotFound,
    )));
    let error = unreachable(&refused);
    assert_eq!(error.code, ErrorCode::PlatformNotSupported);
    assert!(error.message.contains("session bus"));
    assert!(!error.message.contains("AT-SPI"));

    let slow = zbus::Error::InputOutput(std::sync::Arc::new(std::io::Error::from(
        ErrorKind::TimedOut,
    )));
    assert_eq!(unreachable(&slow).code, ErrorCode::Timeout);

    let broken = zbus::Error::InputOutput(std::sync::Arc::new(std::io::Error::from(
        ErrorKind::BrokenPipe,
    )));
    assert!(is_transport_failure(&broken));
    let refused = zbus::Error::Failure("no".into());
    assert!(!is_transport_failure(&refused));
}

#[test]
fn the_session_bus_connects_to_the_sampled_endpoint_whatever_the_environment_says() {
    let directory =
        crate::system::test_support::scratch_dir::ScratchDir::new("ad-sbus").into_path();
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("bus");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    listener.set_nonblocking(true).unwrap();
    let sampled = Endpoints::for_session(&format!("unix:path={}", path.display()));
    let deadline = Deadline::after(300).unwrap();
    let _ = open(&sampled, deadline);
    let accepted = listener.accept().is_ok();
    let _ = std::fs::remove_dir_all(&directory);
    assert!(accepted);
}
