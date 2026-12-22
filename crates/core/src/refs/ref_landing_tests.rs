use serde_json::json;

use super::RefLanding;

#[test]
fn a_replacement_landing_is_named_in_the_result_details() {
    let mut details = Some(json!({ "other": 1 }));
    RefLanding::Replacement.note_in(&mut details);
    let details = details.expect("details");
    assert_eq!(details["other"], 1);
    assert_eq!(details["ref_resolution"]["landed_on"], "replacement");
    assert_eq!(details["ref_resolution"]["proof"], "capture");
}

#[test]
fn an_original_landing_adds_nothing() {
    let mut details = None;
    RefLanding::Original.note_in(&mut details);
    assert!(details.is_none());
}

#[test]
fn a_replacement_landing_survives_details_that_are_not_an_object() {
    let mut details = Some(json!("free text"));
    RefLanding::Replacement.note_in(&mut details);
    let details = details.expect("details");
    assert_eq!(details["ref_resolution"]["landed_on"], "replacement");
    assert_eq!(details["details"], "free text");
}
