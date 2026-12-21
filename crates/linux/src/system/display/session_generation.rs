//! A counter the memo bumps each time it builds a record: two reads carry the
//! same generation only when one record served both.

use std::sync::atomic::{AtomicU64, Ordering};

use super::session_capabilities::Reach;

static GENERATIONS: AtomicU64 = AtomicU64::new(0);

pub(super) fn next() -> u64 {
    GENERATIONS.fetch_add(1, Ordering::Relaxed) + 1
}

pub(super) fn failure(variable: &str, value: &str, reach: Reach) -> (bool, String) {
    match reach {
        Reach::Missing => (
            false,
            format!("{variable}={value} names a server that is not running"),
        ),
        _ => (true, format!("{variable}={value} refused the connection")),
    }
}
