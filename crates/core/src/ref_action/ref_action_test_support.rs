use super::{
    ResolvedRefAction, capture_pre_artifact, dispatch_resolved_landing, finish_artifacts,
    preflight_resolved,
};
use crate::{ActionRequest, ActionResult, AppError, actionability};

pub(crate) fn execute_resolved(
    target: ResolvedRefAction<'_>,
    request: ActionRequest,
    lease: &crate::InteractionLease,
) -> Result<ActionResult, AppError> {
    let pre = capture_pre_artifact(
        target.context,
        target.adapter,
        target.entry,
        target.deadline,
    );
    let stability =
        actionability::StabilityExpectation::permissive(target.entry.geometry.bounds_hash);
    preflight_resolved(&target, &request, stability)?;
    let resolved = Some(crate::refs::resolve_saved_ref::resolve_saved_ref(
        target.adapter,
        target.entry,
        target.deadline,
        None,
    )?);
    let result =
        dispatch_resolved_landing(target.target, request, lease, resolved).map(|dispatched| {
            dispatched.after_release.settle(
                target.adapter,
                &dispatched.handle,
                target.deadline,
                dispatched.result,
            )
        });
    finish_artifacts(target.target, &pre);
    result
}
