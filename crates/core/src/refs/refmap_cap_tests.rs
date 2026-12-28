use super::*;
use crate::refs::tests::entry;

fn nested_entry(depth: usize) -> crate::RefEntry {
    let mut deep = entry("button", Some("x"));
    deep.scope.path = (0..depth).collect();
    deep
}

/// An oversized refmap used to surface as a bare `INTERNAL`, which reads as a
/// crash. The caller can act on it, so it carries its own code, the size it
/// measured against the cap, the depth observed and a safe disposition.
#[test]
fn tree_too_large_names_size_cap_depth_and_a_safe_narrower_retry() {
    let mut map = RefMap::new();
    map.allocate(nested_entry(3));
    map.allocate(nested_entry(7));

    let error = tree_too_large(&map, 1_200_000);

    assert_eq!(error.code, ErrorCode::TreeTooLarge);
    assert_eq!(error.code.as_str(), "TREE_TOO_LARGE");
    assert!(error.message.contains("1200000") && error.message.contains("1048576"));
    let suggestion = error.suggestion.as_deref().unwrap_or_default();
    assert!(
        suggestion.contains("depth 7")
            && suggestion.contains("--skeleton")
            && suggestion.contains("--root")
    );
    let details = error.details.as_ref().unwrap();
    assert_eq!(details["kind"], "refmap_too_large");
    assert_eq!(details["serialized_bytes"], 1_200_000);
    assert_eq!(details["limit_bytes"], MAX_REFMAP_BYTES);
    assert_eq!(details["ref_count"], 2);
    assert_eq!(details["observed_depth"], 7);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert!(error.is_explicitly_retryable());
}
