use agent_desktop_core::{AdapterError, DeliverySemantics, ErrorCode};

use super::*;
use crate::actions::write::mutation::WriteReply;
use crate::tree::capabilities::text_selection::LengthUnit;

#[test]
fn selection_is_deleted_once_and_chunks_advance_the_caret() {
    let mut deletes = Vec::new();
    let mut inserts = Vec::new();
    let mut state = ChunkState::new(
        (5, std::iter::once(1..4).collect()),
        LengthUnit::Utf8Bytes,
        false,
    );

    state
        .send(
            "ab",
            |range| {
                deletes.push(range);
                Ok(WriteReply::Done)
            },
            |at, text| {
                inserts.push((at, text.to_owned()));
                Ok(WriteReply::Done)
            },
        )
        .expect("first chunk");
    state
        .send(
            "cd",
            |range| {
                deletes.push(range);
                Ok(WriteReply::Done)
            },
            |at, text| {
                inserts.push((at, text.to_owned()));
                Ok(WriteReply::Done)
            },
        )
        .expect("second chunk");

    assert_eq!(deletes, vec![(1, 4)]);
    assert_eq!(
        inserts,
        vec![((1, 2), "ab".to_owned()), ((3, 2), "cd".to_owned())]
    );
}

#[test]
fn observed_caret_anchors_tail_retry_after_short_insert() {
    let mut inserts = Vec::new();
    let mut state = ChunkState::new((2, vec![]), LengthUnit::Utf16Units, false);

    state
        .send(
            "😀bc",
            |_| Ok(WriteReply::Done),
            |at, text| {
                inserts.push((at, text.to_owned()));
                Ok(WriteReply::Done)
            },
        )
        .expect("initial chunk");
    state.observe_caret(3);
    state
        .send(
            "bc",
            |_| Ok(WriteReply::Done),
            |at, text| {
                inserts.push((at, text.to_owned()));
                Ok(WriteReply::Done)
            },
        )
        .expect("tail retry");

    assert_eq!(
        inserts,
        vec![((2, 4), "😀bc".to_owned()), ((3, 2), "bc".to_owned())]
    );
}

#[test]
fn failure_after_mutation_marks_delivery_unverified_and_scrubs_secure_text() {
    let mut state = ChunkState::new(
        (0, std::iter::once(0..2).collect()),
        LengthUnit::Utf8Bytes,
        true,
    );
    let error = state
        .send(
            "secret",
            |_| Ok(WriteReply::Done),
            |_, _| Err(AdapterError::new(ErrorCode::ActionFailed, "secret failed")),
        )
        .expect_err("insert failure");

    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    assert!(!error.message.contains("secret"));
    assert!(
        !error
            .platform_detail
            .as_deref()
            .unwrap_or_default()
            .contains("secret")
    );
}

#[test]
fn failure_before_mutation_stays_not_delivered() {
    let mut state = ChunkState::new((0, vec![]), LengthUnit::Utf8Bytes, false);
    let error = state
        .send(
            "hi",
            |_| Ok(WriteReply::Done),
            |_, _| Ok(WriteReply::Absent),
        )
        .expect_err("absent insert");

    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
}
