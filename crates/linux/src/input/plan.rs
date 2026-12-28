use super::step::Step;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Plan {
    pub(crate) steps: Vec<Step>,
    pub(crate) release_origin: Option<(i32, i32)>,
    /// The X client that must hold the input focus for every burst of this plan.
    pub(crate) receiver: Option<u32>,
}
