//! How a `TypeText` action paces its delivery.

/// Echo-paced typing reads the field after each chunk. `FixedIntervalUnit`
/// marks `--interval-ms` keystrokes, which keep their fixed clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TypingMode {
    #[default]
    EchoPaced,
    FixedIntervalUnit,
}
