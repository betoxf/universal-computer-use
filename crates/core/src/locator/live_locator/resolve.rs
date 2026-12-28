use super::incomplete_error::{
    IncompleteLocator, has_deterministic_limit, has_transient_incompleteness,
};
use super::{
    LocatorResolution, LocatorResolveRequest, LocatorStats, ObservationRequest, ObservationRoot,
    ObservedObservation, validate_query, validate_request,
};
use crate::{AppError, adapter::PlatformAdapter, locator::LocatorQuery};
use serde_json::json;
use std::time::{Duration, Instant};

pub fn resolve_query(
    adapter: &dyn PlatformAdapter,
    query: &LocatorQuery,
    root: ObservationRoot<'_>,
    request: &LocatorResolveRequest,
) -> Result<LocatorResolution, AppError> {
    resolve_query_from(adapter, query, request, |deadline, read_names| {
        let mut observation_request =
            ObservationRequest::locator_for_root(query, request, root, deadline);
        if read_names {
            observation_request = observation_request.with_positional_name_evidence();
        }
        let observation_request = observation_request.validate()?;
        crate::tree::renderer_accessibility::observe_tree(adapter, root, &observation_request, None)
            .map(ObservedObservation::whole)
    })
}

/// Resolves a query over trees the caller observes. A caller that already holds
/// the read its root resolution took hands that same tree back here, so the refs
/// it publishes are proven by one observation rather than by a second one.
pub(crate) fn resolve_query_from(
    adapter: &dyn PlatformAdapter,
    query: &LocatorQuery,
    request: &LocatorResolveRequest,
    mut observe: impl FnMut(crate::Deadline, bool) -> Result<ObservedObservation, AppError>,
) -> Result<LocatorResolution, AppError> {
    validate_query(query)?;
    validate_request(request)?;
    let started = Instant::now();
    let deadline = request.deadline;
    let mut aggregate = LocatorStats::default();
    let mut last_incomplete = None;
    let mut selection_retry_used = false;
    let mut read_positional_names = false;
    let target = AttemptTarget {
        adapter,
        query,
        request,
    };
    loop {
        let remaining = deadline.remaining();
        if remaining.is_zero() {
            return Err(
                IncompleteLocator::Deadline(deadline, &aggregate, last_incomplete)
                    .error()
                    .into(),
            );
        }
        match observe(observation_deadline(request), read_positional_names).and_then(|observed| {
            resolve_observed_attempt(target, observed, !read_positional_names, &mut aggregate)
        }) {
            Ok(AttemptOutcome::RetryWithNames(stats)) => {
                aggregate.merge_attempt(&stats);
                read_positional_names = true;
            }
            Ok(AttemptOutcome::Resolved(mut resolution)) => {
                resolution.stats.reads.counts.observation_attempts =
                    resolution.stats.reads.counts.observation_attempts.max(1);
                if !resolution.meta.selection_complete && has_deterministic_limit(&resolution.stats)
                {
                    return Err(IncompleteLocator::Search(&resolution).error().into());
                }
                if !resolution.meta.selection_complete
                    && has_transient_incompleteness(&resolution.stats)
                {
                    last_incomplete = Some(incomplete_evidence(&resolution));
                    aggregate.merge_attempt(&resolution.stats);
                    if deadline.is_expired() {
                        return Err(IncompleteLocator::Deadline(
                            deadline,
                            &aggregate,
                            last_incomplete,
                        )
                        .error()
                        .into());
                    }
                    let remaining = deadline.remaining();
                    crate::wait::deadline::sleep(remaining.min(Duration::from_millis(10)));
                    continue;
                }
                if !resolution.meta.selection_complete && requires_authoritative_result(request) {
                    return Err(IncompleteLocator::Search(&resolution).error().into());
                }
                aggregate.merge_attempt(&resolution.stats);
                aggregate.elapsed_us =
                    u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
                resolution.stats = aggregate;
                return Ok(resolution);
            }
            Err(AppError::Adapter(error))
                if request.materialization == super::LocatorMaterialization::SelectedMatches
                    && super::hydrate::retryable_error(&error)
                    && !selection_retry_used
                    && !deadline.is_expired() =>
            {
                selection_retry_used = true;
                last_incomplete = Some(json!({
                    "phase": "hydration",
                    "code": error.code.as_str(),
                    "details": error.details,
                }));
                let remaining = deadline.remaining();
                crate::wait::deadline::sleep(remaining.min(Duration::from_millis(10)));
            }
            Err(error) => return Err(error),
        }
    }
}

fn requires_authoritative_result(request: &LocatorResolveRequest) -> bool {
    request.materialization == super::LocatorMaterialization::SelectedMatches
        || !matches!(
            request.selection,
            super::LocatorSelection::All { .. }
                | super::LocatorSelection::Limit(_)
                | super::LocatorSelection::Count
        )
}

fn incomplete_evidence(resolution: &LocatorResolution) -> serde_json::Value {
    json!({
        "observed_matches": resolution.meta.total_matches,
        "child_count_changes": resolution.stats.traversal.limits.child_count_changes,
        "cannot_complete": resolution.stats.reads.health.cannot_complete,
        "deadline_exhausted": resolution.stats.reads.health.deadline_exhausted,
    })
}

#[derive(Clone, Copy)]
struct AttemptTarget<'a> {
    adapter: &'a dyn PlatformAdapter,
    query: &'a LocatorQuery,
    request: &'a LocatorResolveRequest,
}

enum AttemptOutcome {
    Resolved(LocatorResolution),
    RetryWithNames(LocatorStats),
}

fn needs_positional_name_read(resolution: &LocatorResolution, tree: &super::ObservedTree) -> bool {
    let has_tokenless_match = resolution.matches.iter().any(|matched| {
        tree.nodes
            .get(matched.document_order as usize)
            .is_some_and(|node| node.evidence.identifiers.element_token().is_none())
    });
    has_tokenless_match
        && tree.nodes.iter().any(|node| {
            node.native_id_is_positional
                && (node.evidence.name.is_unknown()
                    || (node.evidence.value.is_unknown()
                        && node
                            .evidence
                            .role
                            .known()
                            .is_some_and(|role| crate::tree::roles::is_mutable_value_role(role))))
        })
}

fn resolve_observed_attempt(
    target: AttemptTarget<'_>,
    observed: ObservedObservation,
    allow_name_retry: bool,
    aggregate: &mut LocatorStats,
) -> Result<AttemptOutcome, AppError> {
    let ObservedObservation { mut tree, scope } = observed;
    tree.stats.reads.counts.observation_attempts =
        tree.stats.reads.counts.observation_attempts.max(1);
    let evaluation_request = LocatorResolveRequest {
        materialization: match target.request.materialization {
            super::LocatorMaterialization::SelectedMatches => super::LocatorMaterialization::None,
            other => other,
        },
        ..*target.request
    };
    let (mut resolution, tree) = super::evaluate::evaluate_locator_tree_in(
        tree,
        scope.as_ref(),
        target.query,
        &evaluation_request,
    )?;
    if target.request.materialization == super::LocatorMaterialization::SelectedMatches {
        if allow_name_retry && needs_positional_name_read(&resolution, &tree) {
            return Ok(AttemptOutcome::RetryWithNames(resolution.stats));
        }
        if let Err(error) = super::hydrate::selected_matches(
            target.adapter,
            target.query,
            target.request,
            &mut resolution,
            &tree,
        ) {
            aggregate.merge_attempt(&resolution.stats);
            return Err(error);
        }
    }
    Ok(AttemptOutcome::Resolved(resolution))
}

fn observation_deadline(request: &LocatorResolveRequest) -> crate::Deadline {
    if request.materialization != super::LocatorMaterialization::SelectedMatches {
        return request.deadline;
    }
    let remaining = request.deadline.remaining();
    let reserve = (remaining / 2).min(Duration::from_secs(1));
    request.deadline.capped(remaining.saturating_sub(reserve))
}

#[cfg(test)]
mod budget_tests {
    use super::*;

    #[test]
    fn selected_ref_hydration_has_budget_without_extending_the_operation() {
        let request = LocatorResolveRequest {
            selection: super::super::LocatorSelection::First,
            deadline: crate::Deadline::after(60_000).unwrap(),
            max_raw_depth: 50,
            surface: None,
            materialization: super::super::LocatorMaterialization::SelectedMatches,
        };
        let observation = observation_deadline(&request);
        assert!(observation.was_capped());
        assert!(!request.deadline.was_capped());
        assert_eq!(observation.timeout_ms(), request.deadline.timeout_ms());
        let count_request = LocatorResolveRequest {
            materialization: super::super::LocatorMaterialization::None,
            ..request
        };
        assert_eq!(observation_deadline(&count_request), request.deadline);
    }
}
