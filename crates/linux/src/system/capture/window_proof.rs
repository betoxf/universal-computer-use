use crate::system::window::surface_state::Owner;

/// What one read of a window capture saw: who owns the frame, the one
/// client it maps to, where the window sits and the drawable that frames it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Sight<P, F> {
    pub(crate) owner: Owner,
    pub(crate) client: u32,
    pub(crate) placement: P,
    pub(crate) frame: F,
}

/// Whether a grab that went through the plain path still has a clear cover
/// after it. A grab through a redirect is not checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CoverAfter {
    Clear,
    Covered,
    NotChecked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    Image,
    Changed,
    Covered,
}

/// An image returns only when both reads agree on owner, client, placement
/// and frame drawable and a plain grab still has a clear cover.
pub(crate) fn judge_after<P: PartialEq, F: PartialEq>(
    before: &Sight<P, F>,
    after: &Sight<P, F>,
    cover: CoverAfter,
) -> Verdict {
    if before.owner != after.owner
        || before.client != after.client
        || before.placement != after.placement
        || before.frame != after.frame
    {
        return Verdict::Changed;
    }
    if cover == CoverAfter::Covered {
        return Verdict::Covered;
    }
    Verdict::Image
}

#[cfg(test)]
#[path = "window_proof_tests.rs"]
mod tests;
