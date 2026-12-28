use accessibility_sys::{
    kAXErrorAPIDisabled, kAXErrorActionUnsupported, kAXErrorAttributeUnsupported,
    kAXErrorCannotComplete, kAXErrorFailure, kAXErrorIllegalArgument, kAXErrorInvalidUIElement,
    kAXErrorNoValue, kAXErrorNotImplemented, kAXErrorSuccess,
};

use super::{FULL_SETTLE, REFUSED_SETTLE, WriteCode, settle_write};

#[test]
fn ax_codes_classify_by_whether_the_write_may_have_landed() {
    for error in [
        kAXErrorActionUnsupported,
        kAXErrorAttributeUnsupported,
        kAXErrorNotImplemented,
        kAXErrorNoValue,
        kAXErrorIllegalArgument,
    ] {
        assert_eq!(WriteCode::from_ax(error), WriteCode::Refused);
    }
    for error in [kAXErrorFailure, kAXErrorCannotComplete] {
        assert_eq!(WriteCode::from_ax(error), WriteCode::Uncertain);
    }
    for error in [kAXErrorAPIDisabled, kAXErrorInvalidUIElement] {
        assert_eq!(WriteCode::from_ax(error), WriteCode::NotSent);
    }
    assert_eq!(WriteCode::from_ax(kAXErrorSuccess), WriteCode::Accepted);
}

#[test]
fn every_write_that_was_sent_is_read_back_and_only_a_visible_refusal_changes_nothing() {
    use WriteCode as W;
    use agent_desktop_core::{
        AdapterError, DeliveryObservation, DeliveryOutcome, DeliverySemantics,
    };
    let verified = DeliveryOutcome::Delivered(DeliveryObservation::Verified);
    assert_eq!(settle_write(W::Accepted, true, Ok(true)).unwrap(), verified);
    assert_eq!(
        settle_write(W::Uncertain, true, Ok(true)).unwrap(),
        verified
    );
    assert_eq!(settle_write(W::Refused, true, Ok(true)).unwrap(), verified);
    assert_eq!(
        settle_write(W::Accepted, false, Ok(true))
            .unwrap_err()
            .disposition,
        DeliverySemantics::delivered_unverified()
    );
    assert_eq!(
        settle_write(W::Refused, false, Ok(true)).unwrap(),
        DeliveryOutcome::NotDelivered
    );
    assert!(settle_write(W::Uncertain, false, Err(AdapterError::permission_denied())).is_err());
    assert_eq!(
        settle_write(W::NotSent, true, Ok(true)).unwrap(),
        DeliveryOutcome::NotDelivered
    );
    assert!(settle_write(W::NotSent, false, Err(AdapterError::permission_denied())).is_err());
}

#[test]
fn a_refused_write_waits_briefly_while_an_accepted_or_uncertain_one_gets_the_full_settle() {
    assert_eq!(WriteCode::Refused.readback_budget(), Some(REFUSED_SETTLE));
    assert!(REFUSED_SETTLE.as_millis() <= 40);
    assert_eq!(WriteCode::Accepted.readback_budget(), Some(FULL_SETTLE));
    assert_eq!(WriteCode::Uncertain.readback_budget(), Some(FULL_SETTLE));
    assert_eq!(WriteCode::NotSent.readback_budget(), None);
}
