use super::*;
use crate::tree::test_support::helpers::x11_client;

fn client(id: u32, title: &str, hidden: bool) -> X11Client {
    X11Client {
        pid: Some(10),
        title: title.into(),
        hidden,
        ..x11_client(id)
    }
}

#[test]
fn the_active_frame_is_the_active_client() {
    assert_eq!(broken_tie(&[4, 9], Some(9), (&[false, true], 1)), Some(9));
    assert_eq!(broken_tie(&[7, 8], Some(8), (&[true, false], 0)), Some(8));
}

#[test]
fn with_two_frames_the_inactive_one_is_the_other_client() {
    assert_eq!(broken_tie(&[4, 9], Some(9), (&[false, true], 0)), Some(4));
    assert_eq!(broken_tie(&[4, 9], Some(4), (&[false, true], 0)), Some(9));
}

#[test]
fn three_same_titled_frames_stay_tied_even_the_active_one() {
    for me in 0..3 {
        let three = (&[true, false, false][..], me);
        assert_eq!(broken_tie(&[4, 9, 12], Some(4), three), None);
    }
    assert_eq!(
        broken_tie(&[4, 9], Some(4), (&[true, false, false], 0)),
        None
    );
}

#[test]
fn a_client_or_a_frame_nobody_accounts_for_leaves_a_tie() {
    assert_eq!(broken_tie(&[4, 9], Some(9), (&[true], 0)), None);
    assert_eq!(
        broken_tie(&[4, 9], Some(9), (&[false, true, false], 1)),
        None
    );
    assert_eq!(broken_tie(&[7, 8, 9], Some(8), (&[true, false], 1)), None);
}

#[test]
fn the_manager_must_name_one_of_the_tied_clients() {
    let pair = (&[false, true][..], 0);
    assert_eq!(broken_tie(&[4, 9], None, pair), None);
    assert_eq!(broken_tie(&[4, 9], Some(77), pair), None);
}

#[test]
fn exactly_one_frame_must_claim_to_be_active() {
    assert_eq!(broken_tie(&[4, 9], Some(9), (&[false, false], 0)), None);
    assert_eq!(broken_tie(&[4, 9], Some(9), (&[true, true], 0)), None);
}

#[test]
fn a_position_outside_the_frames_is_no_frame() {
    assert_eq!(broken_tie(&[4, 9], Some(9), (&[false, true], 2)), None);
}

#[test]
fn tied_clients_agree_on_hidden_or_say_nothing() {
    let shown = [client(4, "Doc", false), client(9, "Doc", false)];
    assert_eq!(
        tied_agree(&shown, &[4, 9], |client| client.hidden),
        Some(false)
    );
    let hidden = [client(4, "Doc", true), client(9, "Doc", true)];
    assert_eq!(
        tied_agree(&hidden, &[4, 9], |client| client.hidden),
        Some(true)
    );
    let mixed = [client(4, "Doc", false), client(9, "Doc", true)];
    assert_eq!(tied_agree(&mixed, &[4, 9], |client| client.hidden), None);
    assert_eq!(
        tied_agree(&mixed, &[4], |client| client.hidden),
        Some(false)
    );
    assert_eq!(tied_agree(&mixed, &[], |client| client.hidden), None);
}
