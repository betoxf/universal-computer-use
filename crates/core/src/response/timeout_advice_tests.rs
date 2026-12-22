use crate::{AdapterError, DeliverySemantics, RetryDisposition};

#[test]
fn a_timeout_with_unsafe_retry_never_says_retry() {
    for disposition in [
        DeliverySemantics::uncertain(),
        DeliverySemantics::delivered_unverified(),
        DeliverySemantics::unknown(),
        DeliverySemantics::not_delivered(),
        DeliverySemantics::delivered_verified(),
    ] {
        let error = AdapterError::timeout("slow").with_disposition(disposition);
        let advice = error.suggestion.unwrap();
        if disposition.retry() == RetryDisposition::Unsafe {
            assert!(advice.contains("Do not retry"), "{advice}");
        } else {
            assert!(advice.contains("retry once"), "{advice}");
        }
    }
}
