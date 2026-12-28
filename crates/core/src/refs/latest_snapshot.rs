//! The latest-snapshot state a namespace reports to `status`.
//!
//! Three states exist. `Absent` means no snapshot is named, or the named one
//! was pruned or deleted. `Present` means the named snapshot loaded. A named
//! snapshot that exists but cannot be read is `Corrupt`, which surfaces as the
//! read error and is never folded into `Absent`.

use crate::{AppError, ErrorCode, RefMap};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LatestSnapshot {
    Absent,
    Present {
        snapshot_id: String,
        ref_count: usize,
    },
}

impl LatestSnapshot {
    pub(crate) fn snapshot_id(&self) -> Option<&str> {
        match self {
            Self::Absent => None,
            Self::Present { snapshot_id, .. } => Some(snapshot_id),
        }
    }

    pub(crate) fn ref_count(&self) -> Option<usize> {
        match self {
            Self::Absent => None,
            Self::Present { ref_count, .. } => Some(*ref_count),
        }
    }
}

/// Reads the state a named pointer resolves to. `Ok(None)` means the pointer
/// names a snapshot that is gone, which the caller settles after it re-reads
/// the pointer; an unreadable snapshot is the error.
pub(crate) fn classify_latest(
    pointer: Option<String>,
    load: impl FnOnce(&str) -> Result<RefMap, AppError>,
) -> Result<Option<LatestSnapshot>, AppError> {
    let Some(snapshot_id) = pointer else {
        return Ok(Some(LatestSnapshot::Absent));
    };
    match load(&snapshot_id) {
        Ok(refmap) => Ok(Some(LatestSnapshot::Present {
            snapshot_id,
            ref_count: refmap.len(),
        })),
        Err(error) if error.code() == ErrorCode::SnapshotNotFound.as_str() => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
#[path = "latest_snapshot_tests.rs"]
mod tests;
