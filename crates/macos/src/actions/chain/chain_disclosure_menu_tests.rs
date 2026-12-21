use std::cell::Cell;

use agent_desktop_core::{
    AdapterError, DeliveryObservation, DeliveryOutcome, DeliverySemantics, ErrorCode,
};

use super::{ShowMenuRoute, route_after_show_menu, settle_open};
use crate::actions::chain::chain_disclosure_steps::imp::DisclosureVerdict;

const SENT: DeliveryOutcome = DeliveryOutcome::Delivered(DeliveryObservation::Unverified);
const SEEN: DeliveryOutcome = DeliveryOutcome::Delivered(DeliveryObservation::Verified);
const NOTHING: DeliveryOutcome = DeliveryOutcome::NotDelivered;

fn read_timeout() -> AdapterError {
    AdapterError::new(ErrorCode::Timeout, "reading the disclosure state timed out")
}

fn refused_press() -> AdapterError {
    AdapterError::new(ErrorCode::ActionFailed, "AXPress was refused")
        .with_disposition(DeliverySemantics::not_delivered())
}

fn permission_denied() -> AdapterError {
    AdapterError::new(ErrorCode::PermDenied, "AXShowMenu was refused")
        .with_disposition(DeliverySemantics::not_delivered())
}

fn show_menu_still_closed() -> ShowMenuRoute {
    route_after_show_menu(Ok(true), || Ok(DisclosureVerdict::StillClosed))
}

fn settle(
    show_menu: ShowMenuRoute,
    press: Vec<Result<DeliveryOutcome, AdapterError>>,
) -> (Result<DeliveryOutcome, DeliverySemantics>, usize) {
    let calls = Cell::new(0usize);
    let mut routes = press.into_iter();
    let mut press = || {
        calls.set(calls.get() + 1);
        routes.next().unwrap_or(Ok(NOTHING))
    };
    let outcome = settle_open(show_menu, &mut press).map_err(|error| error.disposition);
    (outcome, calls.get())
}

#[test]
fn a_show_menu_observed_still_closed_falls_through_to_a_press_that_opens_the_menu() {
    assert_eq!(
        settle(show_menu_still_closed(), vec![Ok(SEEN)]),
        (Ok(SEEN), 1)
    );
}

#[test]
fn a_show_menu_observed_still_closed_keeps_the_dispatch_when_the_press_shows_nothing() {
    let (outcome, presses) = settle(show_menu_still_closed(), vec![Ok(NOTHING)]);
    assert_eq!(outcome, Err(DeliverySemantics::delivered_unverified()));
    assert_eq!(presses, 1);
}

#[test]
fn a_show_menu_observed_still_closed_keeps_the_dispatch_when_the_press_fails() {
    let (outcome, presses) = settle(show_menu_still_closed(), vec![Err(refused_press())]);
    assert_eq!(outcome, Err(DeliverySemantics::delivered_unverified()));
    assert_eq!(presses, 1);
}

#[test]
fn a_show_menu_with_an_unreadable_effect_stops_before_the_press() {
    let show_menu = route_after_show_menu(Ok(true), || Ok(DisclosureVerdict::Unobserved));
    assert_eq!(
        settle(show_menu, vec![Ok(SEEN)]),
        (Ok(SENT), 0),
        "an unreadable effect must not mutate a second time"
    );
}

#[test]
fn a_show_menu_read_error_after_dispatch_stops_before_the_press() {
    let show_menu = route_after_show_menu(Ok(true), || Err(read_timeout()));
    assert_eq!(
        settle(show_menu, vec![Ok(SEEN)]),
        (Err(DeliverySemantics::delivered_unverified()), 0),
        "a dispatch with an unknown effect must not mutate a second time"
    );
}

#[test]
fn a_show_menu_that_was_not_delivered_tries_the_press() {
    assert!(matches!(
        route_after_show_menu(Ok(false), || Ok(DisclosureVerdict::Opened)),
        ShowMenuRoute::Absent
    ));
    assert_eq!(settle(ShowMenuRoute::Absent, vec![Ok(SEEN)]), (Ok(SEEN), 1));
    assert_eq!(
        settle(ShowMenuRoute::Absent, vec![Ok(NOTHING)]),
        (Ok(NOTHING), 1)
    );
}

#[test]
fn a_show_menu_observed_open_ends_the_search_before_the_press() {
    let show_menu = route_after_show_menu(Ok(true), || Ok(DisclosureVerdict::Opened));
    assert!(matches!(
        show_menu,
        ShowMenuRoute::Settled(DeliveryOutcome::Delivered(DeliveryObservation::Verified))
    ));
    assert_eq!(settle(show_menu, vec![Ok(SEEN)]), (Ok(SEEN), 0));
}

#[test]
fn a_show_menu_that_could_not_be_sent_propagates_without_the_press() {
    let show_menu =
        route_after_show_menu(Err(permission_denied()), || Ok(DisclosureVerdict::Opened));
    assert_eq!(
        settle(show_menu, vec![Ok(SEEN)]),
        (Err(DeliverySemantics::not_delivered()), 0)
    );
}

#[test]
fn both_actions_sending_nothing_report_nothing_delivered() {
    assert_eq!(
        settle(ShowMenuRoute::Absent, vec![Ok(NOTHING)]),
        (Ok(NOTHING), 1)
    );
}
