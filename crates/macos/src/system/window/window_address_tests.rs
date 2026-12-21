use super::*;

/// One window number can name two accessibility windows, as when an
/// application puts a dialog over its window. A read observes the window either
/// way, while a window command reports `AMBIGUOUS_TARGET` instead of mutating
/// one of them.
#[test]
fn one_number_naming_two_windows_is_kept_for_a_read_and_refused_for_a_command() {
    assert_eq!(
        WindowUse::Observation.duplicates(),
        DuplicateWindows::KeepAll
    );
    assert_eq!(WindowUse::Command.duplicates(), DuplicateWindows::Reject);
}
