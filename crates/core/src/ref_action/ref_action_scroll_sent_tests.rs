#[test]
fn a_scroll_that_ran_out_of_time_may_have_moved_the_view_whatever_it_claims() {
    use crate::{AdapterError, DeliverySemantics, ErrorCode};
    let timed_out = AdapterError::new(ErrorCode::Timeout, "the scroll ran out of time")
        .with_disposition(DeliverySemantics::not_delivered());
    assert!(super::scroll_was_sent(&timed_out));
    let refused = AdapterError::new(ErrorCode::ActionNotSupported, "no scroll route")
        .with_disposition(DeliverySemantics::not_delivered());
    assert!(!super::scroll_was_sent(&refused));
}
