/// What the root of a walk says about every node below it: whether the root
/// already sits below a web document, and whether its toolkit reports view ids
/// under the `id` attribute (L3-32).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct RootFacts {
    pub(crate) in_web: bool,
    pub(crate) view_ids: bool,
}
