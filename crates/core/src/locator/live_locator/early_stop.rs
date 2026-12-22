use super::{
    LocatorEvidence, LocatorIdentifierStats, LocatorSelection,
    match_verdict::MatchVerdict,
    predicate::{normalize_query, self_verdict},
};
use crate::locator::LocatorQuery;
use std::sync::Arc;

/// A bounded selection's reason to stop an observation walk: the walk reads
/// nodes in document order, so once `needed` nodes satisfy the query on their
/// own evidence, every node before the last of them has been read and the
/// rest of the window cannot change the selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EarlyStop {
    query: Arc<LocatorQuery>,
    needed: u32,
}

impl EarlyStop {
    pub(crate) fn for_selection(query: &LocatorQuery, selection: LocatorSelection) -> Option<Self> {
        let needed = matches_needed(selection)?;
        is_node_local(query).then(|| Self {
            query: Arc::new(normalize_query(query)),
            needed,
        })
    }

    pub fn is_match(&self, evidence: &LocatorEvidence) -> bool {
        self_verdict(
            &self.query,
            evidence,
            &mut LocatorIdentifierStats::default(),
        ) == MatchVerdict::Match
    }

    pub fn reached(&self, matches_read: u32) -> bool {
        matches_read >= self.needed
    }
}

/// How many matches a selection reads before the rest of the window cannot
/// change it. Only a bounded selection has one: the unbounded and
/// whole-set selections keep reading so their totals stay true.
pub(crate) fn matches_needed(selection: LocatorSelection) -> Option<u32> {
    match selection {
        LocatorSelection::First => Some(1),
        LocatorSelection::Nth(index) => index.checked_add(1),
        LocatorSelection::Limit(limit) => (limit > 0).then_some(limit),
        LocatorSelection::Strict
        | LocatorSelection::All { .. }
        | LocatorSelection::Count
        | LocatorSelection::Last => None,
    }
}

fn is_node_local(query: &LocatorQuery) -> bool {
    query.has_text.is_none()
        && query.identity.native_id.is_none()
        && query.containment.has.is_none()
        && query.containment.has_not.is_none()
}

#[cfg(test)]
#[path = "early_stop_tests.rs"]
mod tests;
