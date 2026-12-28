use agent_desktop_core::{
    ActionResult, AdapterError, AppError, ErrorCode, ErrorPayload, InteractionPolicy, Response,
};
use serde_json::{Map, Value};

use crate::actions::popup_verify::confirm;
use crate::actions::select::miss_error;
use crate::actions::select::select_index;
use crate::actions::select::select_popup::Search;
use crate::actions::write::text_write::{editable_text_ignored, write_ignored};
use crate::input::deliver::reject_standalone;
use crate::input::held_scope::no_private_runtime;
use crate::input::keyboard::keysym_step::KeysymStep;
use crate::input::physical::frame_active::window_inactive;
use crate::input::physical::keyboard_focus::{Prepared, refused};
use crate::input::release_state::{ReleaseState, with_emergency_release};
use crate::input::wayland::edge_report::with_progress;
use crate::input::wayland::edge_send::pointer_refusal;
use crate::input::wayland::layout::refuse_unreachable;
use crate::system::capture::wayland_crop;
use crate::system::display::backend::mutter::unknown_transform;
use crate::system::display::display_error::{DisplayCause, display_cause_error};
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::display::session_route::{Intent, input_route_with};
use crate::system::display::session_services::Facts;
use crate::tree::AtspiElement;
use crate::tree::live_read::pointer_refusal::display_mapping;
use crate::tree::placement::transform::Uncalibrated;
use crate::tree::resolve::resolve_errors::no_candidate;

const GOLDEN: &str = include_str!("../../../tests/fixtures/linux-contract-details.json");

fn envelope(error: AdapterError) -> Value {
    let payload = ErrorPayload::from_app_error(&AppError::Adapter(error));
    let response = serde_json::to_value(Response::err("contract", payload)).expect("serializes");
    response["error"].clone()
}

fn stopped_delivery() -> AdapterError {
    AdapterError::new(ErrorCode::ActionFailed, "delivery stopped")
}

fn focus_lost_after_the_grab() -> AdapterError {
    Prepared::FocusWritten.account(refused())
}

fn current() -> Vec<(&'static str, AdapterError)> {
    let release = with_emergency_release(
        ReleaseState::resumed(2, true).enrich_error(stopped_delivery(), "Release the keys"),
        false,
    );
    let step = KeysymStep {
        keysym: 0x00e9,
        down: true,
    };
    let expanded = ActionResult::satisfied_without_delivery("expand");
    vec![
        ("resolve_no_candidate", no_candidate()),
        ("selection_index_unproven", select_index::unproven()),
        ("wayland_session", pointer_refusal("A click")),
        ("window_active", window_inactive(Some(false))),
        ("display_mapping", wayland_crop::unproven()),
        (
            "pointer_display_mapping",
            display_mapping(Uncalibrated::RatioUnmatched),
        ),
        ("monitor_transform", unknown_transform(9)),
        (
            "physical_delivery_started",
            input_route_with(
                &SessionCapabilities::for_test(
                    DesktopTransport::BusOnly(DisplayCause::NotConfigured),
                    None,
                ),
                &Facts::UNREAD,
                Intent::Pointer,
            )
            .expect_err("no display"),
        ),
        ("raw_input_emitted", reject_standalone("key-down")),
        (
            "requires_daemon_owned_transaction",
            reject_standalone("mouse-down"),
        ),
        ("delivered_events", with_progress(stopped_delivery(), 3)),
        ("emergency_release_posted", release.clone()),
        ("emergency_release_acknowledged", release),
        ("write_ignored", write_ignored()),
        (
            "toolkit_ignores_editable_text",
            editable_text_ignored(InteractionPolicy::headed(), "type"),
        ),
        (
            "character_outside_layout",
            refuse_unreachable(&[step]).expect_err("outside the layout"),
        ),
        (
            "search_incomplete",
            miss_error(&Search::<AtspiElement>::Incomplete),
        ),
        (
            "popup_not_observed",
            confirm(expanded, Some(true), &[], Some(&[]), || None).expect_err("no popup"),
        ),
        (
            "display_unavailable",
            display_cause_error(&DisplayCause::NotConfigured),
        ),
        ("held_input_unrecorded", no_private_runtime()),
        ("focus_outcome", focus_lost_after_the_grab()),
    ]
}

#[test]
fn every_contract_string_matches_its_golden_entry() {
    let golden: Map<String, Value> = serde_json::from_str(GOLDEN).expect("fixture parses");
    let actual = current();
    let mut names: Vec<&str> = actual.iter().map(|(name, _)| *name).collect();
    names.sort_unstable();
    let mut golden_names: Vec<&str> = golden.keys().map(String::as_str).collect();
    golden_names.sort_unstable();
    assert_eq!(
        names, golden_names,
        "fixture entries and contract names differ"
    );
    for (name, error) in actual {
        let produced = envelope(error);
        assert_eq!(&produced, &golden[name], "contract entry {name} changed");
    }
}
