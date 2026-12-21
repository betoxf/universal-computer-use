use agent_desktop_core::ProcessIdentity;

use super::*;
use crate::system::display::display_error::DisplayCause;
use crate::system::display::session_capabilities::DesktopTransport;
use crate::system::focus::focus_window::seam_manager::Step;
use crate::system::focus::focus_window::seam_world::{Initial, Spec, x11_world};
use crate::system::process::process_facts;
use crate::tree::test_support::helpers::deadline;

fn hidden_spec(steps: &[Step]) -> Spec {
    let mut spec = Spec::new(Initial::Other, steps, &["activate"]);
    spec.hidden = true;
    spec
}

fn lifted_with(steps: &[Step]) -> Result<Lifted, AdapterError> {
    let (held, client) = x11_world(&hidden_spec(steps));
    let caps =
        SessionCapabilities::for_test(DesktopTransport::X11Native(held.display().to_owned()), None);
    let pid = std::process::id();
    let owner = ProcessIdentity::new(pid, process_facts::read(pid).expect("readable").instance);
    lift(&caps, client, &owner, deadline(10_000))
}

#[test]
fn a_flag_the_manager_clears_inside_the_budget_is_cleared_after_one_request() {
    assert_eq!(
        lifted_with(&[Step::Grant]).expect("a lift"),
        Lifted::Cleared
    );
}

#[test]
fn a_flag_that_stays_set_is_still_hidden_and_names_the_manager() {
    assert_eq!(
        lifted_with(&[Step::Ignore]).expect("a lift"),
        Lifted::StillHidden {
            manager: "Seam WM".to_owned()
        }
    );
}

#[test]
fn a_request_that_cannot_be_sent_is_not_delivered_and_reads_nothing() {
    let caps =
        SessionCapabilities::for_test(DesktopTransport::BusOnly(DisplayCause::NotConfigured), None);
    let pid = std::process::id();
    let owner = ProcessIdentity::new(pid, process_facts::read(pid).expect("readable").instance);
    let error = lift(&caps, 7, &owner, deadline(5_000)).expect_err("a refusal");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
}

#[test]
fn every_failed_request_keeps_its_own_delivery() {
    let error = activation_failed(ControlError::NoDisplay);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    let unconfirmed = activation_failed(ControlError::SendFailed);
    assert_eq!(unconfirmed.disposition, DeliverySemantics::uncertain());
    assert!(
        unconfirmed
            .suggestion
            .expect("readback advice")
            .contains("list-windows")
    );
    let slow = activation_failed(ControlError::TimedOut);
    assert_eq!(slow.code, ErrorCode::Timeout);
    assert_eq!(slow.disposition, DeliverySemantics::not_delivered());
    let stale = activation_failed(ControlError::StaleWindow);
    assert_eq!(stale.code, ErrorCode::StaleRef);
    assert_eq!(stale.disposition, DeliverySemantics::not_delivered());
}

#[test]
fn a_window_that_cannot_be_read_back_is_unknown_not_refused_by_the_manager() {
    let error = settled(false, || Some("Mutter".to_owned())).expect_err("no read-back");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    assert_eq!(
        error.details.expect("details")["cause"],
        "readback_unavailable"
    );
}

#[test]
fn a_window_read_back_still_hidden_names_the_manager_or_the_unnamed_one() {
    assert_eq!(
        settled(true, || Some("Mutter".to_owned())).expect("settled"),
        Lifted::StillHidden {
            manager: "Mutter".to_owned()
        }
    );
    assert_eq!(
        settled(true, || None).expect("settled"),
        Lifted::StillHidden {
            manager: UNNAMED_MANAGER.to_owned()
        }
    );
}
