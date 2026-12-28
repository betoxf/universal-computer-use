use super::{MAX_REFMAP_BYTES, RefMap};
use crate::{AdapterError, DeliverySemantics, ErrorCode};
use serde_json::json;

/// `TREE_TOO_LARGE` for a refmap that serialized above `MAX_REFMAP_BYTES`.
///
/// The observation finished and nothing reached the application, so the
/// disposition is `not_delivered` and a narrower retry is safe. `details`
/// carries the measured size, the cap, the ref count and the deepest recorded
/// ref path, so the caller can judge how far to narrow.
pub(crate) fn tree_too_large(refmap: &RefMap, serialized_bytes: u64) -> AdapterError {
    let observed_depth = deepest_ref_path(refmap);
    AdapterError::new(
        ErrorCode::TreeTooLarge,
        format!(
            "RefMap serialized to {serialized_bytes} bytes across {} refs, above the {MAX_REFMAP_BYTES} byte limit for one snapshot",
            refmap.len()
        ),
    )
    .with_suggestion(format!(
        "Narrow the observation and retry: snapshot --skeleton and then --root @<snapshot_id>:eN to drill into one subtree; a wide tree needs this because --max-depth only helps when the deepest ref (depth {observed_depth}) is the cause; for find, tighten the query or lower --limit"
    ))
    .with_details(json!({
        "kind": "refmap_too_large",
        "serialized_bytes": serialized_bytes,
        "limit_bytes": MAX_REFMAP_BYTES,
        "ref_count": refmap.len(),
        "observed_depth": observed_depth,
        "retryable": true,
    }))
    .with_disposition(DeliverySemantics::not_delivered())
}

fn deepest_ref_path(refmap: &RefMap) -> usize {
    refmap
        .inner
        .values()
        .map(|entry| entry.scope.path.len())
        .max()
        .unwrap_or(0)
}

#[cfg(test)]
#[path = "refmap_cap_tests.rs"]
mod tests;
