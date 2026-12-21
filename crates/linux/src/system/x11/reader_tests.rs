use x11rb::protocol::xproto::GetPropertyReply;

use super::*;

fn reply(type_: u32, format: u8, value: Vec<u8>) -> GetPropertyReply {
    GetPropertyReply {
        format,
        sequence: 0,
        length: 0,
        type_,
        bytes_after: 0,
        value_len: 0,
        value,
    }
}

#[test]
fn an_absent_root_property_is_an_empty_list_and_an_unanswered_read_is_unknown() {
    assert_eq!(
        root_cardinals(Some(reply(0, 0, Vec::new()))),
        Some(Vec::new())
    );
    assert_eq!(root_cardinals(None), None);
    assert_eq!(
        root_cardinals(Some(reply(33, 32, 7u32.to_ne_bytes().to_vec()))),
        Some(vec![7])
    );
    assert_eq!(root_cardinals(Some(reply(33, 16, vec![1, 2]))), None);
}

#[test]
fn a_window_manager_with_no_window_yet_reads_as_ready_with_no_active_window() {
    let state = root_state(Some(vec![9]), Some(Vec::new()), Some(Vec::new()));
    assert!(matches!(state, Ok((None, ref listed)) if listed.is_empty()));
}

#[test]
fn a_zero_active_window_is_no_active_window_and_a_listed_one_stays() {
    assert!(matches!(
        root_state(Some(vec![9]), Some(vec![0]), Some(vec![5])),
        Ok((None, ref listed)) if listed == &[5]
    ));
    assert!(matches!(
        root_state(Some(vec![9]), Some(vec![5]), Some(vec![5, 6])),
        Ok((Some(5), _))
    ));
}

#[test]
fn a_missing_check_window_is_no_window_manager_and_an_unreadable_property_is_unavailable() {
    assert!(matches!(
        root_state(None, Some(Vec::new()), Some(Vec::new())),
        Err(X11Read::NoManager)
    ));
    assert!(matches!(
        root_state(Some(Vec::new()), Some(Vec::new()), Some(Vec::new())),
        Err(X11Read::NoManager)
    ));
    for (active, listed) in [(None, Some(Vec::new())), (Some(Vec::new()), None)] {
        assert!(matches!(
            root_state(Some(vec![9]), active, listed),
            Err(X11Read::Unavailable)
        ));
    }
}
