use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocatorCardinality {
    Zero,
    One,
    Many { observed: u32, exact: bool },
    Incomplete { observed: u32 },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LocatorActivationStats {
    pub attempted: bool,
    pub succeeded: bool,
    pub ready: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LocatorLimitStats {
    pub node_hits: u64,
    pub edge_hits: u64,
    pub child_hits: u64,
    pub child_label_hits: u64,
    pub text_hits: u64,
    pub depth_hits: u64,
    pub child_count_changes: u64,
}

impl LocatorLimitStats {
    pub(crate) fn merge(&mut self, other: &Self) {
        self.node_hits += other.node_hits;
        self.edge_hits += other.edge_hits;
        self.child_hits += other.child_hits;
        self.child_label_hits += other.child_label_hits;
        self.text_hits += other.text_hits;
        self.depth_hits += other.depth_hits;
        self.child_count_changes += other.child_count_changes;
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LocatorTraversalStats {
    pub nodes_visited: u64,
    pub peak_handles_owned: u64,
    pub max_raw_depth: u8,
    pub max_logical_depth: u8,
    pub web_wrapper_nodes: u64,
    pub cycles_skipped: u64,
    pub limits: LocatorLimitStats,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LocatorReadCounts {
    pub observation_attempts: u64,
    pub attribute_batches: u64,
    pub attributes_requested: u64,
    pub child_reads: u64,
    pub action_reads: u64,
    pub fallback_reads: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LocatorReadHealth {
    pub cannot_complete: u64,
    pub native_read_failures: u64,
    pub deadline_exhausted: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LocatorReadStats {
    #[serde(flatten)]
    pub counts: LocatorReadCounts,
    #[serde(flatten)]
    pub health: LocatorReadHealth,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LocatorIdentifierStats {
    pub values_observed: u64,
    pub nodes_with_identifiers: u64,
    pub nodes_with_multiple_identifiers: u64,
    pub preferred_matches: u64,
    pub fallback_matches: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LocatorSemanticReadStats {
    pub child_label_reads: u64,
    pub promotion_reads: u64,
    pub settable_reads: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LocatorEvaluationStats {
    pub query_clause_count: u32,
    pub text_clause_count: u32,
    pub memo_cells_evaluated: u64,
    pub self_filter_candidates: u64,
    pub matched_nodes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LocatorStats {
    pub activation: LocatorActivationStats,
    pub traversal: LocatorTraversalStats,
    pub reads: LocatorReadStats,
    pub identifiers: LocatorIdentifierStats,
    pub semantic_reads: LocatorSemanticReadStats,
    pub evaluation: LocatorEvaluationStats,
    pub elapsed_us: u64,
}

impl LocatorStats {
    pub(crate) fn merge_observation(&mut self, other: &Self) {
        self.activation.attempted |= other.activation.attempted;
        self.activation.succeeded |= other.activation.succeeded;
        self.activation.ready |= other.activation.ready;
        self.traversal.nodes_visited += other.traversal.nodes_visited;
        self.traversal.peak_handles_owned = self
            .traversal
            .peak_handles_owned
            .max(other.traversal.peak_handles_owned);
        self.traversal.max_raw_depth = self
            .traversal
            .max_raw_depth
            .max(other.traversal.max_raw_depth);
        self.traversal.max_logical_depth = self
            .traversal
            .max_logical_depth
            .max(other.traversal.max_logical_depth);
        self.traversal.web_wrapper_nodes += other.traversal.web_wrapper_nodes;
        self.traversal.cycles_skipped += other.traversal.cycles_skipped;
        self.traversal.limits.merge(&other.traversal.limits);
        self.reads.counts.observation_attempts += other.reads.counts.observation_attempts;
        self.reads.counts.attribute_batches += other.reads.counts.attribute_batches;
        self.reads.counts.attributes_requested += other.reads.counts.attributes_requested;
        self.reads.counts.child_reads += other.reads.counts.child_reads;
        self.reads.counts.action_reads += other.reads.counts.action_reads;
        self.reads.counts.fallback_reads += other.reads.counts.fallback_reads;
        self.reads.health.cannot_complete += other.reads.health.cannot_complete;
        self.reads.health.native_read_failures += other.reads.health.native_read_failures;
        self.reads.health.deadline_exhausted += other.reads.health.deadline_exhausted;
        self.identifiers.values_observed += other.identifiers.values_observed;
        self.identifiers.nodes_with_identifiers += other.identifiers.nodes_with_identifiers;
        self.identifiers.nodes_with_multiple_identifiers +=
            other.identifiers.nodes_with_multiple_identifiers;
        self.semantic_reads.child_label_reads += other.semantic_reads.child_label_reads;
        self.semantic_reads.promotion_reads += other.semantic_reads.promotion_reads;
        self.semantic_reads.settable_reads += other.semantic_reads.settable_reads;
    }

    pub(crate) fn merge_attempt(&mut self, other: &Self) {
        self.merge_observation(other);
        self.merge_evaluation(other);
    }

    pub(crate) fn merge_evaluation(&mut self, other: &Self) {
        self.identifiers.preferred_matches += other.identifiers.preferred_matches;
        self.identifiers.fallback_matches += other.identifiers.fallback_matches;
        self.evaluation.query_clause_count = self
            .evaluation
            .query_clause_count
            .max(other.evaluation.query_clause_count);
        self.evaluation.text_clause_count = self
            .evaluation
            .text_clause_count
            .max(other.evaluation.text_clause_count);
        self.evaluation.memo_cells_evaluated += other.evaluation.memo_cells_evaluated;
        self.evaluation.self_filter_candidates += other.evaluation.self_filter_candidates;
        self.evaluation.matched_nodes += other.evaluation.matched_nodes;
    }
}
