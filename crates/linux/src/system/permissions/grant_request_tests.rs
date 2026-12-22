use super::*;
use crate::system::display::session_services::{Facts, ServiceFact};
use crate::system::test_support::scratch_dir::ScratchDir;

#[test]
fn the_request_requires_each_input_intent_to_have_a_route() {
    use crate::system::display::session_route::portal_requirement;
    use ServiceFact::{Absent, Present, Unread};
    let none = Facts::filled(Absent);
    assert_eq!(portal_requirement(&none), Present);
    assert_eq!(
        portal_requirement(&Facts {
            virtual_pointer: Present,
            ..none
        }),
        Present
    );
    assert_eq!(
        portal_requirement(&Facts {
            virtual_keyboard: Present,
            ..none
        }),
        Present
    );
    assert_eq!(
        portal_requirement(&Facts {
            remote_desktop: Present,
            ..none
        }),
        Absent
    );
    assert_eq!(portal_requirement(&Facts::filled(Unread)), Unread);
}

#[test]
fn an_issued_token_is_stored_once_and_a_missing_one_stores_nothing() {
    let dir = ScratchDir::new("ad-request-save");
    assert!(save_issued(Some(&dir), Some("tok_1")));
    assert_eq!(read_in(&dir).as_deref(), Some("tok_1"));
    assert!(save_issued(Some(&dir), Some("tok_1")));
    assert!(!save_issued(Some(&dir), None));
    assert!(!save_issued(None, Some("tok_1")));
    let _ = std::fs::remove_dir_all(&dir);
}
