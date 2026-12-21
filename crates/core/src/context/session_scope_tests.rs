use super::ENDED_SESSION_SUGGESTION;

#[test]
fn an_ended_session_is_never_told_to_omit_the_session() {
    assert!(!ENDED_SESSION_SUGGESTION.contains("omit --session"));
    assert!(ENDED_SESSION_SUGGESTION.contains("session start"));
}
