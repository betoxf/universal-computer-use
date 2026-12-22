use std::cell::Cell;
use std::time::Duration;

use agent_desktop_core::{AdapterError, DeliverySemantics};

use super::{
    ACTIVE_BUDGET, Poll, active_of, active_verdict, focus_lost, needs_compositor_proof, poll_after,
    poll_reads,
};
use crate::system::focus::active_proof::ActiveProofVerdict;
use crate::tree::test_support::helpers::words;

fn check_of(error: &AdapterError) -> Option<&str> {
    error.details.as_ref()?["check"].as_str()
}

fn compositor_moved() -> Result<(), AdapterError> {
    ActiveProofVerdict::CompositorDisagrees.refusal()
}

fn polls_until_settled(reads: &[Option<bool>], budget: Duration) -> (Poll, usize) {
    let limit = poll_reads(budget);
    for (attempt, read) in reads.iter().enumerate() {
        match poll_after(*read, attempt as u128, limit) {
            Poll::PauseThenRead => {}
            done => return (done, attempt),
        }
    }
    (Poll::PauseThenRead, reads.len())
}

#[test]
fn a_state_set_with_the_active_bit_is_active() {
    assert!(active_of(&words(&[1, 25])));
}

#[test]
fn a_state_set_without_the_active_bit_is_inactive() {
    assert!(!active_of(&words(&[8, 25])));
}

#[test]
fn the_active_bit_is_read_from_its_own_position_only() {
    assert!(!active_of(&words(&[33])));
}

#[test]
fn a_frame_that_is_not_active_or_unreadable_refuses_not_delivered_with_its_cause() {
    for (read, cause) in [(Some(false), "not_active"), (None, "unreadable")] {
        let error = active_verdict(read, || Ok(())).unwrap_err();
        assert_eq!(check_of(&error), Some("window_active"));
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
        assert_eq!(error.details.expect("details")["cause"], cause);
    }
    let inactive = active_verdict(Some(false), || Ok(())).unwrap_err();
    assert!(inactive.suggestion.as_deref().unwrap().contains("dialog"));
}

#[test]
fn the_compositor_is_never_asked_about_a_frame_that_is_not_active() {
    let asked = Cell::new(false);
    let error = active_verdict(Some(false), || {
        asked.set(true);
        Ok(())
    })
    .unwrap_err();
    assert!(!asked.get(), "the frame alone refused it");
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
}

#[test]
fn the_proof_is_asked_on_every_check_with_no_memory_of_an_earlier_one() {
    let asked = Cell::new(0);
    let proof = || {
        asked.set(asked.get() + 1);
        Ok(())
    };
    active_verdict(Some(true), proof).expect("the first batch");
    active_verdict(Some(true), proof).expect("the next batch");
    assert_eq!(asked.get(), 2, "a passed check is never remembered");
}

#[test]
fn a_refusal_after_input_is_worded_as_a_lost_focus() {
    let refused = active_verdict(Some(true), compositor_moved).expect_err("the compositor moved");
    assert_eq!(refused.disposition, DeliverySemantics::not_delivered());
    let lost = focus_lost(refused);
    assert_eq!(check_of(&lost), Some("window_active"));
    assert_eq!(lost.details.expect("details")["cause"], "lost");
    assert!(
        lost.message
            .contains("could no longer be confirmed active while keys were being sent"),
        "{}",
        lost.message
    );
}

#[test]
fn a_frame_that_never_reports_active_spends_the_whole_budget_then_refuses() {
    let reads = vec![Some(false); 100];
    let (verdict, attempt) = polls_until_settled(&reads, ACTIVE_BUDGET);
    assert_eq!(verdict, Poll::Spent);
    assert_eq!(attempt as u128, poll_reads(ACTIVE_BUDGET));
    assert!(active_verdict(Some(false), || Ok(())).is_err());
}

#[test]
fn a_frame_that_becomes_active_after_two_polls_proceeds() {
    let (verdict, attempt) =
        polls_until_settled(&[Some(false), Some(false), Some(true)], ACTIVE_BUDGET);
    assert_eq!((verdict, attempt), (Poll::Settled, 2));
    assert!(active_verdict(Some(true), || Ok(())).is_ok());
}

#[test]
fn a_check_between_batches_reads_once_and_never_pauses() {
    assert_eq!(poll_reads(Duration::ZERO), 0);
    assert_eq!(
        poll_after(Some(false), 0, poll_reads(Duration::ZERO)),
        Poll::Spent,
        "a later check reads once and never pauses"
    );
}

#[test]
fn only_a_session_that_cannot_activate_a_window_asks_the_compositor() {
    use crate::system::display::session_route::{Refusal, Route};
    assert!(!needs_compositor_proof(&Route::X11(":0".into())));
    for route in [
        Route::MutterRemoteDesktop,
        Route::VirtualDevices,
        Route::PortalEis,
        Route::Unavailable(Refusal::WaylandSession),
    ] {
        assert!(needs_compositor_proof(&route), "{route:?}");
    }
}
