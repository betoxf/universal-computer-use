use super::child_read::ChildRead;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ChildSourceAvailability {
    Available,
    Unavailable,
    Unknown,
}

impl ChildRead {
    /// Whether the element answered the question at all. A list it does not
    /// expose, or one whose read failed, is not an empty list.
    pub(crate) fn answered(&self) -> bool {
        self.source_availability == ChildSourceAvailability::Available
    }

    /// A read a source that refused to enumerate its children produces.
    #[cfg(test)]
    pub(crate) fn unanswered() -> Self {
        Self::unavailable(Default::default())
    }
}
