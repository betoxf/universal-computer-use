use super::*;

#[test]
fn the_peer_of_a_socket_is_named_by_its_process_id() {
    let (left, right) = UnixStream::pair().unwrap();

    assert_eq!(peer_pid(&left), Some(std::process::id()));
    assert_eq!(peer_pid(&right), Some(std::process::id()));
}

#[test]
fn the_image_of_a_live_process_is_resolved() {
    assert!(image_path_of(std::process::id()).is_some());
}
