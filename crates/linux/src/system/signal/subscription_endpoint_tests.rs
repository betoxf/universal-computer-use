use std::os::unix::net::UnixListener;

use agent_desktop_core::Deadline;

use super::session;
use crate::system::context::cached_connection::Endpoints;

#[test]
fn a_subscription_open_connects_to_the_sampled_endpoint_whatever_the_environment_says() {
    let directory = crate::system::test_support::scratch_dir::ScratchDir::new("ad-sub").into_path();
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("bus");
    let listener = UnixListener::bind(&path).unwrap();
    listener.set_nonblocking(true).unwrap();
    let sampled = Endpoints::for_session(&format!("unix:path={}", path.display()));
    let _ = session(&sampled, Deadline::after(300).unwrap());
    let accepted = listener.accept().is_ok();
    let _ = std::fs::remove_dir_all(&directory);
    assert!(accepted);
}
