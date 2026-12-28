use std::os::unix::net::UnixListener;
use std::time::{Duration, Instant};

use agent_desktop_core::Deadline;

use super::Link;
use crate::system::test_support::scratch_dir::ScratchDir;

#[test]
fn a_compositor_that_accepts_and_never_answers_ends_the_connect_at_the_deadline() {
    let dir = ScratchDir::new("seat");
    let path = dir.join("wayland-silent");
    let _listener = UnixListener::bind(&path).expect("a listening socket");
    let started = Instant::now();
    let error = Link::connect_at(&path, Deadline::after(400).expect("a deadline"))
        .err()
        .expect("a silent compositor is no connection");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the connect took {:?}",
        started.elapsed()
    );
    assert!(
        error.code != agent_desktop_core::ErrorCode::Internal,
        "{error:?}"
    );
}
