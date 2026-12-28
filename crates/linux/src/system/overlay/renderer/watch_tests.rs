use std::io::{Error, ErrorKind};

use super::SessionReading::{Finished, Live, Unreadable};
use super::*;

fn body(text: &str) -> std::io::Result<Vec<u8>> {
    Ok(text.as_bytes().to_vec())
}

#[test]
fn a_manifest_is_classified_by_what_it_records() {
    assert_eq!(
        classify(body(r#"{"cursor_overlay":{"enabled":true}}"#)),
        Live
    );
    assert_eq!(
        classify(body(r#"{"cursor_overlay":{"enabled":false}}"#)),
        Finished
    );
    assert_eq!(
        classify(body(r#"{"ended_at":7,"cursor_overlay":{"enabled":true}}"#)),
        Finished
    );
    assert_eq!(
        classify(body(
            r#"{"ended_at":null,"cursor_overlay":{"enabled":true}}"#
        )),
        Live
    );
    assert_eq!(classify(body("{}")), Finished);
    assert_eq!(classify(Err(Error::from(ErrorKind::NotFound))), Finished);
}

#[test]
fn a_half_written_or_unreadable_manifest_is_unreadable() {
    assert_eq!(classify(body(r#"{"cursor_ov"#)), Unreadable);
    assert_eq!(classify(body(r#"{"cursor_overlay":{}}"#)), Unreadable);
    assert_eq!(
        classify(Err(Error::from(ErrorKind::PermissionDenied))),
        Unreadable
    );
}

#[test]
fn a_finished_session_ends_on_its_second_reading_in_a_row() {
    let mut watch = SessionWatch::default();
    assert!(!watch.observe("s", Finished));
    assert!(watch.observe("s", Finished));
}

#[test]
fn an_unreadable_manifest_ends_the_session_on_the_fifth_reading_in_a_row() {
    let mut watch = SessionWatch::default();
    assert_eq!(UNREADABLE_LIMIT, 5);
    for reading in 1..5 {
        assert!(!watch.observe("s", Unreadable), "reading {reading}");
    }
    assert!(watch.observe("s", Unreadable));
}

#[test]
fn a_live_reading_starts_the_count_again() {
    let mut watch = SessionWatch::default();
    for _ in 1..UNREADABLE_LIMIT {
        watch.observe("s", Unreadable);
    }
    assert!(!watch.observe("s", Live));
    for _ in 1..UNREADABLE_LIMIT {
        assert!(!watch.observe("s", Unreadable));
    }
    assert!(watch.observe("s", Unreadable));
}

#[test]
fn sessions_are_counted_apart_and_forgotten_when_they_leave() {
    let mut watch = SessionWatch::default();
    assert!(!watch.observe("a", Finished));
    assert!(!watch.observe("b", Finished));
    watch.keep_only(&["b".to_owned()]);
    assert!(!watch.observe("a", Finished));
    assert!(watch.observe("b", Finished));
}
