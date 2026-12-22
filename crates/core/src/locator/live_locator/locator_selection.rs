#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocatorSelection {
    Strict,
    All {
        limit: Option<u32>,
    },
    /// An explicit bound: the first `n` matches, read until `n` are found.
    Limit(u32),
    Count,
    First,
    Last,
    Nth(u32),
}
