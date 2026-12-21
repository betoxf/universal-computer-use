use crate::{
    AdapterError, Deadline, ErrorCode, adapter::TreeOptions, locator::LocatorQuery,
    snapshot::snapshot_surface::SnapshotSurface,
};

use super::{
    EarlyStop, EvidenceRequirements, LocatorResolveRequest, ObservationBudget,
    evidence_plan::EvidencePlan,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservationRequest {
    pub deadline: Deadline,
    pub max_raw_depth: u8,
    pub max_logical_depth: u8,
    pub surface: SnapshotSurface,
    evidence_plan: EvidencePlan,
    pub budget: ObservationBudget,
    pub observation_mode: ObservationMode,
    /// Set when the selection is bounded: an adapter that walks in document
    /// order may stop once this says enough matches were read.
    pub early_stop: Option<EarlyStop>,
}

/// The observation-mode sub-struct: shallow-traversal and renderer-
/// accessibility handling for a web-wrapped target. The Windows adapter reads
/// `force_renderer_accessibility` to decide whether a still-thin post-settle
/// tree demands the `--force-renderer-accessibility` guidance or a bare tree
/// back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ObservationMode {
    /// Shallow overview traversal: `max_logical_depth` is clamped to 3 and
    /// truncated containers are annotated with `children_count` rather than
    /// descended into.
    pub skeleton: bool,
    /// Only the snapshot of a whole window or application sets it. The
    /// adapter then reads the visible rows of a long table and reports the
    /// total in `children_count`. A drill-down, a locator and a ref proof must
    /// see every row, so none of them sets it.
    pub visible_rows: bool,
    /// The caller will pass Chromium's `--force-renderer-accessibility`
    /// (via the `--force-electron-a11y` CLI flag), so the adapter should not
    /// guess at guidance; it returns the tree it observed.
    pub force_renderer_accessibility: bool,
    /// The read only resolves a saved ref: it needs identity evidence and the
    /// child structure, never geometry or actions, so an adapter may skip them.
    pub identity_only: bool,
}

impl ObservationRequest {
    /// The finite native traversal ceiling shared by observation and ref resolution.
    pub const MAX_RAW_DEPTH: u8 = 128;

    pub fn validate(self) -> Result<Self, AdapterError> {
        self.budget.validate()?;
        if !(1..=Self::MAX_RAW_DEPTH).contains(&self.max_raw_depth) {
            return Err(AdapterError::new(
                ErrorCode::InvalidArgs,
                format!(
                    "max_raw_depth must be between 1 and {}",
                    Self::MAX_RAW_DEPTH
                ),
            ));
        }
        if self.max_logical_depth > self.max_raw_depth {
            return Err(AdapterError::new(
                ErrorCode::InvalidArgs,
                format!(
                    "max depth {} exceeds the supported maximum of {}",
                    self.max_logical_depth, self.max_raw_depth
                ),
            )
            .with_suggestion(format!(
                "Use a max depth of {} or less, or drill into a subtree with snapshot --root <ref>",
                self.max_raw_depth
            )));
        }
        if self.observation_mode.skeleton && self.max_logical_depth > 3 {
            return Err(AdapterError::new(
                ErrorCode::InvalidArgs,
                "skeleton observations support a maximum logical depth of 3",
            ));
        }
        self.evidence_plan.validate()?;
        Ok(self)
    }

    pub fn snapshot(options: &TreeOptions, deadline: Deadline) -> Self {
        let mut requirements = EvidenceRequirements::snapshot();
        requirements.ref_evidence.descriptors = true;
        Self {
            deadline,
            max_raw_depth: Self::MAX_RAW_DEPTH,
            max_logical_depth: Self::snapshot_logical_depth(options),
            surface: options.surface,
            evidence_plan: EvidencePlan::uniform(requirements),
            budget: ObservationBudget::default(),
            observation_mode: ObservationMode {
                skeleton: options.skeleton,
                visible_rows: false,
                force_renderer_accessibility: options.force_renderer_accessibility,
                identity_only: false,
            },
            early_stop: None,
        }
    }

    /// The logical depth a snapshot request presents for these options: a
    /// skeleton is an overview, so it never presents more than three levels.
    pub fn snapshot_logical_depth(options: &TreeOptions) -> u8 {
        if options.skeleton {
            options.max_depth.min(3)
        } else {
            options.max_depth
        }
    }

    pub fn locator(
        query: &LocatorQuery,
        request: &LocatorResolveRequest,
        deadline: Deadline,
    ) -> Self {
        Self {
            deadline,
            max_raw_depth: request.max_raw_depth,
            max_logical_depth: request.max_raw_depth,
            surface: SnapshotSurface::Window,
            evidence_plan: EvidencePlan::uniform(EvidenceRequirements::locator(query, request)),
            budget: ObservationBudget::default(),
            observation_mode: ObservationMode::default(),
            early_stop: EarlyStop::for_selection(query, request.selection),
        }
    }

    pub(crate) fn locator_for_root(
        query: &LocatorQuery,
        request: &LocatorResolveRequest,
        root: super::ObservationRoot<'_>,
        deadline: Deadline,
    ) -> Self {
        Self {
            surface: request.surface.unwrap_or_else(|| root.surface()),
            ..Self::locator(query, request, deadline)
        }
    }

    pub(crate) fn selected_hydration(
        query: &LocatorQuery,
        root: super::ObservationRoot<'_>,
        deadline: Deadline,
    ) -> Self {
        Self {
            deadline,
            max_raw_depth: 1,
            max_logical_depth: 0,
            surface: root.surface(),
            evidence_plan: EvidencePlan::rooted(
                EvidenceRequirements::snapshot(),
                EvidenceRequirements::query(query),
            ),
            budget: ObservationBudget::default(),
            observation_mode: ObservationMode::default(),
            early_stop: None,
        }
    }

    pub fn evidence_for_raw_depth(&self, raw_depth: u8) -> EvidenceRequirements {
        self.evidence_plan.for_raw_depth(raw_depth)
    }

    pub fn descendant_evidence(&self) -> EvidenceRequirements {
        self.evidence_plan.descendants()
    }

    pub fn hydrates_root_name_from_children(&self) -> bool {
        self.evidence_plan.hydrates_root_name_from_children()
    }

    /// Adds name and value reads so tokenless positional rows can be proven by name.
    pub(crate) fn with_positional_name_evidence(mut self) -> Self {
        self.evidence_plan = self.evidence_plan.with_names_and_values();
        self
    }
}

#[cfg(test)]
#[path = "observation_request_tests.rs"]
mod tests;
