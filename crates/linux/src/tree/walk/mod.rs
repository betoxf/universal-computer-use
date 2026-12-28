use agent_desktop_core::{LocatorLimitStats, ObservationRequest};

use crate::tree::element::child_list::CHILD_LIST_LIMIT;
use crate::tree::element::child_view::ChildSlots;
use root_facts::RootFacts;

pub(super) mod level;
pub(crate) mod root_facts;
pub(super) mod walker;
#[cfg(test)]
pub(super) mod walker_depth_tests;
pub(super) mod walker_expand;
#[cfg(test)]
pub(super) mod walker_tests;
pub(super) mod wrapper;

const DEFAULT_MAX_RAW_DEPTH: usize = ObservationRequest::MAX_RAW_DEPTH as usize;
const DEFAULT_MAX_NODES: usize = 10_000;
const DEFAULT_MAX_EDGES: usize = 100_000;
const DEFAULT_MAX_CHILDREN: usize = CHILD_LIST_LIMIT;
const DEFAULT_MAX_FIELD_BYTES: usize = 64 * 1024;

/// How far a walk may go before it marks the rest truncated, and whether its
/// root already sits below a web document. Raw depth counts every node on the
/// path; logical depth skips wrapper nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WalkLimits {
    pub(crate) max_raw_depth: usize,
    pub(crate) max_logical_depth: usize,
    pub(crate) budget: WalkBudget,
    pub(crate) max_children: usize,
    pub(crate) bulk_children: usize,
    pub(crate) max_field_bytes: usize,
    pub(crate) root: RootFacts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WalkBudget {
    pub(crate) max_nodes: usize,
    pub(crate) max_edges: usize,
}

impl Default for WalkBudget {
    fn default() -> Self {
        Self {
            max_nodes: DEFAULT_MAX_NODES,
            max_edges: DEFAULT_MAX_EDGES,
        }
    }
}

impl Default for WalkLimits {
    fn default() -> Self {
        Self {
            max_raw_depth: DEFAULT_MAX_RAW_DEPTH,
            max_logical_depth: DEFAULT_MAX_RAW_DEPTH,
            budget: WalkBudget::default(),
            max_children: DEFAULT_MAX_CHILDREN,
            bulk_children: DEFAULT_MAX_CHILDREN,
            max_field_bytes: DEFAULT_MAX_FIELD_BYTES,
            root: RootFacts::default(),
        }
    }
}

impl WalkLimits {
    /// The limits an observation request asks for: its depths and its budget.
    pub(crate) fn for_request(request: &ObservationRequest) -> Self {
        Self {
            max_raw_depth: usize::from(request.max_raw_depth),
            max_logical_depth: usize::from(request.max_logical_depth),
            budget: WalkBudget {
                max_nodes: request.budget.max_nodes,
                max_edges: request.budget.max_edges,
            },
            max_children: request.budget.max_children_per_node,
            bulk_children: request.budget.max_children_per_node,
            max_field_bytes: request.budget.max_field_bytes,
            root: RootFacts::default(),
        }
    }
}

/// One visited node with the children the walk descended into. `truncated`
/// is set when children exist that the walk did not read. `child_count` is the
/// length of the child list when it was read and the subtree is cut short.
/// `source_index` is the node's place in its parent's child list, kept when
/// siblings are skipped so refs derived from it stay in document order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WalkedNode<P> {
    pub(crate) payload: P,
    pub(crate) children: Vec<WalkedNode<P>>,
    pub(crate) truncated: bool,
    pub(crate) child_count: Option<u32>,
    pub(crate) source_index: usize,
    pub(crate) in_web_document: bool,
}

/// What the walk needs to know about a node before it admits the node's
/// children: whether the node costs a level of logical depth, and whether it
/// opens a web document.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct NodeClass {
    pub(crate) wrapper: bool,
    pub(crate) web_document: bool,
    /// A list, table or tree, whose many rows a walk may read in part.
    pub(crate) bulk: bool,
}

/// What a walk met on the way: the limits it hit and the shape of the tree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct WalkCounts {
    pub(crate) limits: LocatorLimitStats,
    pub(crate) cycles_skipped: u64,
    pub(crate) wrapper_nodes: u64,
    pub(crate) max_logical_depth: usize,
}

impl WalkCounts {
    pub(in crate::tree) fn note_node(&mut self, class: NodeClass, logical_depth: usize) {
        self.wrapper_nodes += u64::from(class.wrapper);
        self.max_logical_depth = self.max_logical_depth.max(logical_depth);
    }

    pub(in crate::tree) fn note_hits(&mut self, hits: &LocatorLimitStats, cycles: u64) {
        self.limits.node_hits += hits.node_hits;
        self.limits.edge_hits += hits.edge_hits;
        self.limits.child_hits += hits.child_hits;
        self.cycles_skipped += cycles;
    }
}

/// What reading one node of a level produced: its payload and the children to
/// descend into. `children_unread` is set when the node's child list could not
/// be read, so its subtree is unknown; `gone` is set when the node vanished
/// from the bus after its parent listed it. `slots` is set when the node
/// reports more children than were listed: it names the index in the parent of
/// each listed child and the count the node reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Expansion<P, K> {
    pub(crate) payload: P,
    pub(crate) children: Vec<K>,
    pub(crate) children_unread: bool,
    pub(crate) gone: bool,
    pub(crate) slots: Option<ChildSlots>,
}

impl<P, K> Expansion<P, K> {
    #[cfg(test)]
    pub(crate) fn read(payload: P, children: Vec<K>) -> Self {
        Self {
            payload,
            children,
            children_unread: false,
            gone: false,
            slots: None,
        }
    }
}

/// A finished walk. `complete` is false when any subtree was cut short.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Walk<P> {
    pub(crate) root: WalkedNode<P>,
    pub(crate) complete: bool,
    pub(crate) node_count: usize,
    pub(crate) max_depth: usize,
    pub(crate) counts: WalkCounts,
}

/// Which of a node's children the walk may descend into.
pub(in crate::tree) struct Admission {
    pub(in crate::tree) indices: Vec<usize>,
    pub(in crate::tree) truncated: bool,
    pub(in crate::tree) considered: usize,
    pub(in crate::tree) cycles: u64,
    pub(in crate::tree) hits: LocatorLimitStats,
}

/// Decides which children of a node are admitted. `indices` are positions in
/// the node's own child list, in order. A child already on the path from the
/// root is skipped as a cycle; that is not a truncation. A child shared by
/// two siblings' subtrees is not on the path and is admitted under both. A
/// child list longer than the per-node cap, an edge budget that is spent and a
/// node budget that is spent each cut the list and are counted.
pub(in crate::tree) fn admit_children<K: PartialEq>(
    children: &[K],
    ancestors: &[&K],
    admitted: usize,
    edges: usize,
    limits: &WalkLimits,
) -> Admission {
    let mut hits = LocatorLimitStats::default();
    let mut considered = children.len();
    if considered > limits.max_children {
        considered = limits.max_children;
        hits.child_hits = 1;
    }
    let edge_room = limits.budget.max_edges.saturating_sub(edges);
    if considered > edge_room {
        considered = edge_room;
        hits.edge_hits = 1;
    }
    let mut cycles = 0;
    let mut eligible = Vec::with_capacity(considered);
    for (index, child) in children.iter().enumerate().take(considered) {
        if ancestors.contains(&child) {
            cycles += 1;
        } else {
            eligible.push(index);
        }
    }
    let room = limits.budget.max_nodes.saturating_sub(admitted);
    if eligible.len() > room {
        hits.node_hits = 1;
    }
    let truncated = hits.child_hits + hits.edge_hits + hits.node_hits > 0;
    eligible.truncate(room);
    Admission {
        indices: eligible,
        truncated,
        considered,
        cycles,
        hits,
    }
}
