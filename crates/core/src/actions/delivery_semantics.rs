use serde::{Deserialize, Deserializer, Serialize, Serializer, ser::SerializeStruct};

use crate::{AdapterError, DeliveryDisposition, RetryDisposition};

/// Guidance for a teardown failure that followed a completed operation: name
/// the state to inspect, never the mutation to re-run.
const CLEANUP_AFTER_DELIVERY: &str = "The operation already ran, but cleaning up its session \
                                      failed. Inspect the current desktop state before taking \
                                      further action.";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DeliverySemantics {
    #[default]
    Unknown,
    NotDelivered,
    DeliveryUncertain,
    DeliveredUnverified,
    DeliveredVerified,
}

impl DeliverySemantics {
    pub const fn unknown() -> Self {
        Self::Unknown
    }

    pub const fn not_delivered() -> Self {
        Self::NotDelivered
    }

    pub const fn uncertain() -> Self {
        Self::DeliveryUncertain
    }

    pub const fn delivered_unverified() -> Self {
        Self::DeliveredUnverified
    }

    pub const fn delivered_verified() -> Self {
        Self::DeliveredVerified
    }

    /// The monotonic delivery lattice: `NotDelivered`, `DeliveryUncertain`,
    /// `DeliveredUnverified`, then `DeliveredVerified`. `Unknown` rises to any
    /// known floor, and an already stronger disposition is never lowered.
    pub const fn at_least(self, floor: Self) -> Self {
        if floor.rank() > self.rank() {
            floor
        } else {
            self
        }
    }

    const fn rank(self) -> u8 {
        match self {
            Self::Unknown => 0,
            Self::NotDelivered => 1,
            Self::DeliveryUncertain => 2,
            Self::DeliveredUnverified => 3,
            Self::DeliveredVerified => 4,
        }
    }

    /// Folds the per-entry outcomes of one batch command into a single
    /// disposition. A failure whose dispatch may have started makes the whole
    /// batch delivered-unverified; verified dismissals beside only
    /// never-dispatched failures stay verified. The retry is unsafe even then,
    /// because a re-run captures a fresh listing and could dismiss entries
    /// that arrived after this run.
    pub fn merged(dismissed: usize, failures: &[Self]) -> Self {
        if failures
            .iter()
            .any(|failure| *failure != Self::not_delivered())
        {
            return Self::delivered_unverified();
        }
        if dismissed == 0 {
            return Self::not_delivered();
        }
        Self::delivered_verified()
    }

    /// Merges a session's result with the outcome of tearing that session down.
    ///
    /// Teardown runs after the wrapped call finished, so its failure is
    /// reported without erasing what the call accomplished: the returned error
    /// carries at least the floor `delivered_floor` derives from the completed
    /// value, and a consumer is never invited to retry work that already
    /// reached the application. When the completed work is no longer safe to
    /// re-run, the teardown error's own suggestion is replaced as well: it
    /// describes the step that failed, not the mutation that already ran. A
    /// failed call keeps its own error, because its disposition already
    /// describes what that failure delivered.
    pub fn merge_session_cleanup<T>(
        result: Result<T, AdapterError>,
        cleanup: Result<(), AdapterError>,
        delivered_floor: impl FnOnce(&T) -> Self,
    ) -> Result<T, AdapterError> {
        match (result, cleanup) {
            (Ok(value), Ok(())) => Ok(value),
            (Ok(value), Err(close_err)) => {
                let disposition = close_err.disposition.at_least(delivered_floor(&value));
                let error = close_err.with_disposition(disposition);
                let error = if disposition.retry() == RetryDisposition::Unsafe {
                    error.with_suggestion(CLEANUP_AFTER_DELIVERY)
                } else {
                    error
                };
                Err(error)
            }
            (Err(err), Ok(())) => Err(err),
            (Err(err), Err(close_err)) => {
                tracing::warn!(
                    error = %close_err,
                    "session cleanup also failed after the operation failed"
                );
                Err(err)
            }
        }
    }

    pub const fn delivery(self) -> DeliveryDisposition {
        match self {
            Self::Unknown => DeliveryDisposition::Unknown,
            Self::NotDelivered => DeliveryDisposition::NotDelivered,
            Self::DeliveryUncertain => DeliveryDisposition::DeliveryUncertain,
            Self::DeliveredUnverified => DeliveryDisposition::DeliveredUnverified,
            Self::DeliveredVerified => DeliveryDisposition::DeliveredVerified,
        }
    }

    pub const fn retry(self) -> RetryDisposition {
        match self {
            Self::NotDelivered => RetryDisposition::Safe,
            Self::DeliveryUncertain | Self::DeliveredUnverified | Self::DeliveredVerified => {
                RetryDisposition::Unsafe
            }
            Self::Unknown => RetryDisposition::Unknown,
        }
    }
}

impl Serialize for DeliverySemantics {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut state = serializer.serialize_struct("DeliverySemantics", 2)?;
        state.serialize_field("delivery", &self.delivery())?;
        state.serialize_field("retry", &self.retry())?;
        state.end()
    }
}

impl<'de> Deserialize<'de> for DeliverySemantics {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        let delivery = value
            .get("delivery")
            .cloned()
            .ok_or_else(|| serde::de::Error::missing_field("delivery"))?;
        let retry = value
            .get("retry")
            .cloned()
            .ok_or_else(|| serde::de::Error::missing_field("retry"))?;
        let delivery =
            DeliveryDisposition::deserialize(delivery).map_err(serde::de::Error::custom)?;
        let retry = RetryDisposition::deserialize(retry).map_err(serde::de::Error::custom)?;
        let semantics = match delivery {
            DeliveryDisposition::Unknown => Self::Unknown,
            DeliveryDisposition::NotDelivered => Self::NotDelivered,
            DeliveryDisposition::DeliveryUncertain => Self::DeliveryUncertain,
            DeliveryDisposition::DeliveredUnverified => Self::DeliveredUnverified,
            DeliveryDisposition::DeliveredVerified => Self::DeliveredVerified,
        };
        if semantics.retry() != retry {
            return Err(serde::de::Error::custom(
                "delivery and retry dispositions are inconsistent",
            ));
        }
        Ok(semantics)
    }
}

#[cfg(test)]
#[path = "delivery_semantics_tests.rs"]
mod tests;
