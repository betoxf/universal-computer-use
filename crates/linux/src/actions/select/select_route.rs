use agent_desktop_core::{
    ActionResult, ActionStep, AdapterError, DeliveryObservation, DeliverySemantics,
    InteractionLease, InteractionPolicy, KeyCombo, StepMechanism,
};
use serde_json::json;

use super::select_index::{UNPROVEN_INDEX_KIND, verification};
use super::select_pointer_combo::is_pointer_combo;
use super::select_popup::{Search, is_popup_dropdown, name_matches, search};
use super::select_verb::selected_child;
use super::{BusReader, no_route};
use crate::actions::call::Target;
use crate::actions::select::handle_of;
use crate::input::physical::target_keyboard::press_key_global_steps;
use crate::input::physical::target_pointer::{ClickSpec, click_steps};
use crate::input::physical::target_world::LiveWorld;
use crate::system::SharedBus;
use crate::tree::AtspiElement;
use crate::tree::capabilities::action_read::{NodeView, read_node_view};
use crate::tree::live_read::live_offscreen::toolkit_of;
use crate::tree::properties::toolkit_trust::{combo_name_is_value, combo_selection_is_live};
use crate::tree::vocabulary::role_numbers::COMBO_BOX;
use crate::tree::vocabulary::states::{SELECTED, SHOWING};

#[derive(Debug)]
pub(crate) enum Route<N> {
    Popup,
    PointerCombo,
    Search(Search<N>),
}

/// The one route decision `select` and its preflight share. A popup or
/// pointer-combo select has its own route, so its search does not even run.
pub(crate) fn classify<N>(
    popup: bool,
    pointer_combo: bool,
    find: impl FnOnce() -> Result<Search<N>, AdapterError>,
) -> Result<Route<N>, AdapterError> {
    if popup {
        Ok(Route::Popup)
    } else if pointer_combo {
        Ok(Route::PointerCombo)
    } else {
        find().map(Route::Search)
    }
}

pub(in crate::actions) fn classify_target(
    target: &Target<'_>,
    view: &NodeView,
    reader: &mut BusReader<'_>,
    display_value: &str,
) -> Result<Route<AtspiElement>, AdapterError> {
    let popup = is_popup_dropdown(target, view)?;
    classify(popup, is_pointer_combo(view), || {
        search(reader, target.element, display_value)
    })
}

/// The part of `select` that decides, by reading alone, that the target has
/// no selection route. Any other outcome is left to `select` itself.
pub(crate) fn refuse_unroutable(
    target: &Target<'_>,
    display_value: &str,
) -> Result<(), AdapterError> {
    let view = target.view()?;
    let mut reader = BusReader::of(target);
    refusal_for(&classify_target(target, &view, &mut reader, display_value)?)
}

fn refusal_for<N>(route: &Route<N>) -> Result<(), AdapterError> {
    match route {
        Route::Search(Search::NotFound { selectable: false }) => Err(no_route()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_desktop_core::{DeliverySemantics, ErrorCode};

    #[test]
    fn a_search_with_no_selection_route_refuses_before_any_scroll() {
        let route = Route::<()>::Search(Search::NotFound { selectable: false });
        let error = refusal_for(&route).unwrap_err();
        assert_eq!(error.code, ErrorCode::ActionNotSupported);
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    }

    #[test]
    fn a_popup_or_pointer_combo_route_is_never_refused_and_never_searched() {
        for (popup, combo) in [(true, false), (false, true), (true, true)] {
            let route = classify::<()>(popup, combo, || panic!("the search must not run"))
                .expect("classified");
            assert!(refusal_for(&route).is_ok());
        }
        let route = classify::<()>(false, false, || Ok(Search::NotFound { selectable: false }))
            .expect("classified");
        assert!(refusal_for(&route).is_err());
    }

    #[test]
    fn every_other_search_outcome_is_left_to_the_select_itself() {
        assert!(refusal_for::<()>(&Route::Search(Search::NotFound { selectable: true })).is_ok());
        assert!(refusal_for::<()>(&Route::Search(Search::Ambiguous)).is_ok());
        assert!(refusal_for::<()>(&Route::Search(Search::Incomplete)).is_ok());
    }
}

const OBJECT_REPLACEMENT: char = '\u{fffc}';

/// A select that Gecko applies moves the page's value and fires no `change`
/// or `input` event, so the page's own logic never runs: the state read-back
/// proves the selection and not the application's commit, and the answer is
/// then unverified (L30-43).
pub(in crate::actions) fn commit_unobserved(
    no_change_event: bool,
    verdict: Option<bool>,
) -> Option<bool> {
    if no_change_event && verdict == Some(true) {
        None
    } else {
        verdict
    }
}

/// A selection written to the container's own selection state, with no action
/// of the item, never reaches the application's handler for that item. Its
/// read-back proves the state it wrote and not the application's response,
/// so a verified read-back is reported as unproven.
pub(in crate::actions) fn state_write_is_unproven(
    outcome: agent_desktop_core::DeliveryOutcome,
) -> agent_desktop_core::DeliveryOutcome {
    use agent_desktop_core::{DeliveryObservation, DeliveryOutcome};
    match outcome {
        DeliveryOutcome::Delivered(DeliveryObservation::Verified) => {
            DeliveryOutcome::observed(commit_unobserved(true, Some(true)))
        }
        other => other,
    }
}

pub(in crate::actions) fn says_something(shown: &str) -> bool {
    shown
        .chars()
        .any(|char| !char.is_whitespace() && char != OBJECT_REPLACEMENT)
}

pub(in crate::actions) fn combo_evidence(
    value: Option<&str>,
    name: Option<&str>,
    wanted: &str,
    name_is_value: bool,
) -> Option<bool> {
    if let Some(shown) = value.filter(|shown| says_something(shown)) {
        return Some(name_matches(shown, wanted));
    }
    let name = name.filter(|name| says_something(name))?;
    name_is_value.then(|| name_matches(name, wanted))
}

fn combo_value_matches(view: &NodeView, wanted: &str, name_is_value: bool) -> Option<bool> {
    if view.role() != Some(COMBO_BOX) {
        return None;
    }
    combo_evidence(view.value(), view.name(), wanted, name_is_value)
}

fn holder_selection_is_live(holder: &Target<'_>) -> bool {
    holder
        .view()
        .is_ok_and(|view| view.role() == Some(COMBO_BOX))
        && combo_selection_is_live(&toolkit_of(holder.bus, holder.element, holder.deadline))
}

/// A row the toolkit no longer shows, as when choosing it moved the window to
/// the page behind it, reports no selection either way, so an unselected
/// reading proves the choice failed only on a row that is on screen.
pub(in crate::actions) fn selection_of_shown_row(
    selected: Option<bool>,
    showing: Option<bool>,
) -> Option<bool> {
    match (selected, showing) {
        (Some(true), _) => Some(true),
        (Some(false), Some(true)) => Some(false),
        _ => None,
    }
}

pub(in crate::actions) fn read_verification(
    bus: &SharedBus,
    root: &Target<'_>,
    item: &AtspiElement,
    wanted: &str,
    container: Option<&Target<'_>>,
) -> Option<bool> {
    let name_is_value = combo_name_is_value(&toolkit_of(bus, root.element, root.deadline));
    if let Some(owner) = root.element.ancestry().combo_owner() {
        return read_node_view(bus, &handle_of(&owner), root.deadline)
            .ok()
            .and_then(|view| combo_value_matches(&view, wanted, name_is_value));
    }
    let combo = read_node_view(bus, root.handle, root.deadline)
        .ok()
        .and_then(|view| combo_value_matches(&view, wanted, name_is_value));
    let selected = read_node_view(bus, &handle_of(item), root.deadline)
        .ok()
        .and_then(|view| selection_of_shown_row(view.state(SELECTED), view.state(SHOWING)));
    let child = container
        .filter(|holder| holder_selection_is_live(holder))
        .and_then(selected_child);
    verification(combo, selected, child.as_ref(), item)
}

const SEMANTIC_ROUTE: &str = "Selection.SelectChild";
const POINTER_ROUTE: &str = "XTEST.click";

/// The pointer and the keys a headed select uses once no semantic route can
/// carry it. A headless select has none, so it never holds one.
pub(crate) trait Pointer {
    fn click(&self, element: &AtspiElement) -> Result<Vec<ActionStep>, AdapterError>;
    fn escape(&self) -> Result<Vec<ActionStep>, AdapterError>;
}

pub(crate) struct LivePointer<'a> {
    pub(crate) bus: &'a SharedBus,
    pub(crate) lease: &'a InteractionLease,
    pub(crate) policy: InteractionPolicy,
}

impl LivePointer<'_> {
    fn world(&self) -> LiveWorld<'_> {
        LiveWorld::new(self.bus, self.lease)
    }
}

impl Pointer for LivePointer<'_> {
    fn click(&self, element: &AtspiElement) -> Result<Vec<ActionStep>, AdapterError> {
        click_steps(
            &self.world(),
            element,
            ClickSpec::left(1, None),
            self.policy,
            self.lease.deadline(),
        )
    }

    fn escape(&self) -> Result<Vec<ActionStep>, AdapterError> {
        let combo = KeyCombo {
            key: "escape".to_owned(),
            modifiers: Vec::new(),
        };
        press_key_global_steps(&self.world(), &combo, self.lease.deadline())
    }
}

/// The answer for a select whose wanted choice is already the one in place:
/// the pointer click is skipped, and the read-back that showed it verifies it.
pub(crate) fn already_satisfied(name: &str) -> ActionResult {
    let step = ActionStep::skipped(POINTER_ROUTE)
        .with_mechanism(StepMechanism::PhysicalSynthetic)
        .with_verified(true);
    ActionResult::satisfied_without_delivery(name).with_steps(vec![step])
}

pub(in crate::actions) fn is_unproven_index(error: &AdapterError) -> bool {
    error.disposition == DeliverySemantics::not_delivered()
        && error
            .details
            .as_ref()
            .and_then(|details| details.get("kind"))
            .is_some_and(|kind| kind == UNPROVEN_INDEX_KIND)
}

fn record_refusal(mut result: ActionResult, refusal: &AdapterError) -> ActionResult {
    result.steps.insert(
        0,
        ActionStep::skipped(SEMANTIC_ROUTE).with_mechanism(StepMechanism::SemanticApi),
    );
    result.details.get_or_insert_with(|| json!({}))["semantic_refusal"] = json!({
        "code": refusal.code,
        "message": refusal.message,
        "details": refusal.details,
    });
    result
}

/// A select whose semantic route was refused because the toolkit's index
/// cannot be mapped to the intended row goes on with the pointer when the
/// request holds one. Every other answer stands, and so does every answer to a
/// headless request.
pub(in crate::actions) fn after_unproven_index(
    pointer: Option<&dyn Pointer>,
    semantic: impl FnOnce() -> Result<ActionResult, AdapterError>,
    by_pointer: impl FnOnce(&dyn Pointer) -> Result<ActionResult, AdapterError>,
) -> Result<ActionResult, AdapterError> {
    match (semantic(), pointer) {
        (Err(refusal), Some(pointer)) if is_unproven_index(&refusal) => {
            by_pointer(pointer).map(|result| record_refusal(result, &refusal))
        }
        (answer, _) => answer,
    }
}

/// The answer for a select the pointer carried: delivered, and verified
/// exactly when the selection reads back as the wanted one. A row that reads
/// unselected after a click proves nothing: a list that opens a page on click
/// never shows a row as selected, so the answer stays unverified.
pub(in crate::actions) fn by_pointer_result(
    mut steps: Vec<ActionStep>,
    observed: DeliveryObservation,
) -> Result<ActionResult, AdapterError> {
    let verified = observed.verified();
    if let Some(last) = steps.last_mut() {
        last.verified = verified;
    }
    let result = ActionResult::delivered_unverified("select").with_steps(steps);
    Ok(match verified {
        Some(true) => result.with_verified_delivery(),
        _ => result,
    })
}

/// The headless refusal of an action that only the pointer can carry.
pub(in crate::actions) fn pointer_required_for(message: &str, suggestion: String) -> AdapterError {
    AdapterError::policy_denied_for_policy(message, InteractionPolicy::headless())
        .with_suggestion(suggestion)
        .with_details(json!({
            "kind": "pointer_required",
            "physical_delivery_started": false,
        }))
}

pub(in crate::actions) fn pointer_required() -> AdapterError {
    pointer_required_for(
        "Selecting this dropdown choice takes the pointer, which the interaction policy does not allow",
        format!(
            "{} The choice is checked against the value it shows. A headless request and a Wayland session cannot open it.",
            agent_desktop_core::headed_mode_suggestion(
                "moves the pointer to open the dropdown on X11"
            )
        ),
    )
}

#[cfg(test)]
#[path = "select_verify_tests.rs"]
mod select_verify_tests;

#[cfg(test)]
#[path = "select_pointer_tests.rs"]
mod select_pointer_tests;
