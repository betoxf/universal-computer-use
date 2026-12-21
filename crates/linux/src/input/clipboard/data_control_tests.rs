use super::*;

#[test]
fn an_owner_is_named_by_the_marker_it_offers() {
    let formats = vec!["text/plain".to_owned(), marker_for("abcdef0123456789")];
    assert_eq!(marker_window(&formats), Some(window_of("abcdef0123456789")));
}

#[test]
fn a_selection_without_the_marker_names_no_owner_of_ours() {
    assert_eq!(marker_window(&["text/plain".to_owned()]), None);
    assert_ne!(window_of("abcdef0123456789"), window_of("abcdef0123456780"));
}

#[test]
fn repeated_offers_stop_at_the_pending_cap_and_an_owner_admits_none() {
    let mut pending = 0;
    for _ in 0..100 {
        if admits_offer(false, pending) {
            pending += 1;
        }
    }
    assert_eq!(pending, MAX_PENDING_OFFERS);
    assert!(!admits_offer(false, MAX_PENDING_OFFERS));
    assert!(!admits_offer(true, 0));
}

#[test]
fn an_offer_keeps_a_bounded_number_of_bounded_mime_types() {
    let mime = "a".repeat(MAX_MIME_BYTES);
    assert!(admits_mime(0, &mime));
    assert!(!admits_mime(0, &"a".repeat(MAX_MIME_BYTES + 1)));
    assert!(admits_mime(MAX_OFFER_MIMES - 1, &mime));
    assert!(!admits_mime(MAX_OFFER_MIMES, &mime));
}

#[test]
fn an_owner_state_keeps_no_offer_once_it_ignores_them() {
    let mut state = State::default();
    assert!(!state.ignore_offers);
    state.ignore_offers();
    assert!(state.ignore_offers);
    assert!(state.offers.is_empty());
    assert!(!admits_offer(state.ignore_offers, 0));
}
