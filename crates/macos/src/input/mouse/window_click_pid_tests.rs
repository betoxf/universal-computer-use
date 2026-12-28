use super::*;

#[test]
fn a_missing_library_or_symbol_makes_the_pid_rung_unavailable_and_unsent() {
    assert!(load_symbols_from(c"/nonexistent/lib", [c"a", c"b"]).is_none());
    assert!(
        load_symbols_from(
            c"/usr/lib/libSystem.B.dylib",
            [
                c"definitely_missing_symbol_one",
                c"definitely_missing_symbol_two"
            ],
        )
        .is_none()
    );
    let error = symbols_unavailable();
    assert_eq!(error.code, ErrorCode::ActionNotSupported);
    assert_eq!(
        error.disposition,
        agent_desktop_core::DeliverySemantics::not_delivered()
    );
}
