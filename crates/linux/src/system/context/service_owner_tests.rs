use super::*;

#[test]
fn a_peer_the_kernel_cannot_attest_is_unavailable() {
    assert_eq!(
        PeerLocality::decide(None, |_| true),
        PeerLocality::Unavailable
    );
}

#[test]
fn a_zero_peer_is_in_another_namespace_whatever_proc_says() {
    assert_eq!(
        PeerLocality::decide(Some(0), |_| true),
        PeerLocality::Namespaced
    );
}

#[test]
fn a_peer_outside_this_namespace_is_namespaced() {
    assert_eq!(
        PeerLocality::decide(Some(7), |_| false),
        PeerLocality::Namespaced
    );
}

#[test]
fn a_visible_peer_is_local_whichever_process_opened_the_socket() {
    assert_eq!(
        PeerLocality::decide(Some(7), |pid| pid == 7),
        PeerLocality::Local(7)
    );
}

#[test]
fn this_process_shares_its_own_namespace() {
    assert!(shares_namespace(std::process::id()));
}
