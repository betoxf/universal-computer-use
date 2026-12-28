use agent_desktop_core::{DeliveryDisposition, DeliveryObservation, RetryDisposition};

use super::*;

fn same(a: &i32, b: &i32) -> bool {
    a == b
}

fn run(before: Option<i32>, after: Option<i32>) -> Result<DeliveryObservation, ()> {
    judge_effect(&5, before.as_ref(), after.as_ref(), same, || {
        effect_not_observed("unchanged", "retype")
    })
    .map_err(|_| ())
}

#[test]
fn every_before_and_after_pair_lands_in_one_row() {
    let values = [None, Some(1), Some(5)];
    for before in values {
        for after in values {
            let expected = match (before, after) {
                (_, None) => Ok(DeliveryObservation::Unread),
                (_, Some(5)) => Ok(DeliveryObservation::Verified),
                (Some(old), Some(read)) if old == read => Err(()),
                _ => Ok(DeliveryObservation::Unverified),
            };
            assert_eq!(run(before, after), expected, "{before:?} -> {after:?}");
        }
    }
}

#[test]
fn an_unchanged_read_after_dispatch_is_not_a_not_delivered_error() {
    let error = effect_not_observed("unchanged", "retype");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(
        error.disposition.delivery(),
        DeliveryDisposition::DeliveredUnverified
    );
    assert_eq!(error.disposition.retry(), RetryDisposition::Unsafe);
    let cause = error.details.as_ref().and_then(|d| d.get("cause"));
    assert_eq!(cause.and_then(|c| c.as_str()), Some("write_ignored"));
}
