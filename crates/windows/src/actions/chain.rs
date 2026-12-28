//! Windows rungs for the core delivery chain (`agent_desktop_core::execute_chain`).
//!
//! Each rung names one mechanism, whether the live element offers it, and
//! whether it takes the desktop foreground. The client sets `AutoSetFocus` to
//! false, so a control pattern call takes no foreground (A31-1, A31-2,
//! A31-5). Only `SetFocus` and an expand that can open a popup over the
//! user's window declare the effect; core runs a declared rung only when the
//! policy allows it. Every other rung runs under every policy, in the order
//! listed. Core stops at the first rung that delivers or finds the target
//! already satisfied, and refuses with `POLICY_DENIED` when nothing was
//! delivered and a rung was held back for its effect.

use agent_desktop_core::{
    AdapterError, ChainRung, Deadline, DeliveryOutcome, DeliverySemantics, Effect,
    InteractionPolicy, StepMechanism,
};
use std::time::Duration;

#[cfg(target_os = "windows")]
use crate::actions::mutation::{classify_success, classify_write};
use crate::system::runtime::hresult::UIA_E_ELEMENTNOTENABLED;
#[cfg(target_os = "windows")]
use crate::tree::automation::{UiaFailure, failure_of};
#[cfg(target_os = "windows")]
use crate::tree::element::UIAElement;
#[cfg(target_os = "windows")]
use crate::tree::properties::property_ids::TreeProperty;
#[cfg(target_os = "windows")]
use crate::tree::properties::read_one;
#[cfg(target_os = "windows")]
use uiautomation::patterns::{UILegacyIAccessiblePattern, UISelectionItemPattern};

pub(crate) const INVOKE_LABEL: &str = "InvokePattern.Invoke";
pub(crate) const LEGACY_LABEL: &str = "LegacyIAccessible.DoDefaultAction";
pub(crate) const SELECTION_ITEM_LABEL: &str = "SelectionItemPattern.Select";
pub(crate) const ALREADY_LABEL: &str = "AlreadyInState";

const POLL_SLICE: Duration = Duration::from_millis(25);
const SELFLAG_TAKESELECTION: i32 = 0x2;

/// Re-reads until `reached` holds or `cap`, bounded by the deadline, passes.
/// It reads at least once, so an expired deadline still reports what it saw.
pub(crate) fn poll_until(deadline: Deadline, cap: Duration, reached: impl FnMut() -> bool) -> bool {
    deadline.poll_until(cap, POLL_SLICE, reached, |reached| *reached)
}

/// What a rung that still takes the foreground does to the desktop: it moves
/// focus (`SetFocus`) or opens a popup over the user's window (an expand). A
/// control pattern call declares nothing (A31-2, A31-5).
const TAKES_FOREGROUND: &[Effect] = &[Effect::FocusSteal];

/// Whether `policy` lets a route that takes the foreground run: the check
/// `execute_chain` applies to a rung built with `takes_foreground`, for a
/// caller that gates a route outside a chain.
pub(crate) fn foreground_route_allowed(policy: InteractionPolicy) -> bool {
    TAKES_FOREGROUND
        .iter()
        .all(|effect| policy.require(*effect, "a foreground route").is_ok())
}

/// One rung of a Windows chain, or none when the live element does not offer
/// the mechanism, so a mechanism the element lacks records no step.
pub(crate) fn rung<'a>(
    label: &'static str,
    available: bool,
    takes_foreground: bool,
    run: &'a mut dyn FnMut() -> Result<DeliveryOutcome, AdapterError>,
) -> Option<ChainRung<'a>> {
    available.then(|| ChainRung {
        label,
        effects: if takes_foreground {
            TAKES_FOREGROUND
        } else {
            &[]
        },
        mechanism: StepMechanism::SemanticApi,
        run: Box::new(run),
    })
}

/// The rungs the element offers, in order, for `agent_desktop_core::execute_chain`.
pub(crate) fn offered<const N: usize>(rungs: [Option<ChainRung<'_>>; N]) -> Vec<ChainRung<'_>> {
    rungs.into_iter().flatten().collect()
}

/// Re-dispositions an error raised after a rung already mutated the control.
/// The caller has positive evidence of delivery, so the retry permission the
/// inner error carried no longer describes the world the caller is in.
pub(crate) fn after_delivery(error: AdapterError) -> AdapterError {
    error.with_disposition(DeliverySemantics::delivered_unverified())
}

/// Whether `InvokePattern` is advertised.
#[cfg(target_os = "windows")]
pub(crate) fn invoke_available(element: &UIAElement) -> bool {
    read_one(element, TreeProperty::InvokeAvailable).flag() == Some(true)
}

/// Whether the element names a LegacyIAccessible default action.
#[cfg(target_os = "windows")]
pub(crate) fn legacy_default_action_available(element: &UIAElement) -> bool {
    read_one(element, TreeProperty::LegacyDefaultAction)
        .non_blank_text()
        .is_some()
}

/// Runs the LegacyIAccessible default action and classifies the write.
#[cfg(target_os = "windows")]
pub(crate) fn legacy_default_action(element: &UIAElement) -> Result<bool, AdapterError> {
    legacy_write(element, LEGACY_LABEL, |pattern| pattern.do_default_action())
}

/// Selects the element alone through LegacyIAccessible `Select` with
/// `SELFLAG_TAKESELECTION`, and classifies the write.
#[cfg(target_os = "windows")]
pub(crate) fn legacy_select(element: &UIAElement) -> Result<bool, AdapterError> {
    legacy_write(element, "LegacyIAccessible.Select", |pattern| {
        pattern.select(SELFLAG_TAKESELECTION)
    })
}

/// Selects the element alone through `SelectionItemPattern.Select` and
/// classifies the write.
#[cfg(target_os = "windows")]
pub(crate) fn selection_item_select(element: &UIAElement) -> Result<bool, AdapterError> {
    match element.0.get_pattern::<UISelectionItemPattern>() {
        Ok(pattern) => match pattern.select() {
            Ok(()) => classify_success(),
            Err(error) => classify_write("Select", SELECTION_ITEM_LABEL, &error),
        },
        Err(error) => classify_write("get_pattern", SELECTION_ITEM_LABEL, &error),
    }
}

/// Writes the element's value through LegacyIAccessible `SetValue`.
#[cfg(target_os = "windows")]
pub(crate) fn legacy_set_value(element: &UIAElement, value: &str) -> Result<bool, AdapterError> {
    legacy_write(element, "LegacyIAccessible.SetValue", |pattern| {
        pattern.set_value(value)
    })
}

/// Whether a Legacy call's refusal means the route is absent.
///
/// The LegacyIAccessible bridge answers `UIA_E_ELEMENTNOTENABLED` both for a
/// disabled element and for an enabled element that has no such member: a
/// DirectUI row's "Double Click" default action and the DirectUI search
/// box's `SetValue` fail that way while the element reports IsEnabled true
/// (P3). On an enabled element the refusal is an absent route, so the chain
/// moves on; on a disabled element it stays a refusal.
pub(crate) fn legacy_refusal_is_absent(hresult: i32, element_enabled: Option<bool>) -> bool {
    hresult == UIA_E_ELEMENTNOTENABLED && element_enabled == Some(true)
}

/// Classifies a LegacyIAccessible write that failed, reading the bridge's
/// refusal on an enabled element as an absent route before the write
/// classifier sees it.
#[cfg(target_os = "windows")]
pub(crate) fn classify_legacy_write(
    operation: &str,
    api: &'static str,
    failure: UiaFailure,
    element_enabled: Option<bool>,
) -> Result<bool, AdapterError> {
    if let UiaFailure::Hresult(hresult) = failure
        && legacy_refusal_is_absent(hresult, element_enabled)
    {
        return Ok(false);
    }
    crate::actions::mutation::classify_write_failure(operation, api, failure)
}

/// A pattern press the chain runs and how its failures are classified.
#[cfg(target_os = "windows")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Press {
    Invoke,
    LegacyDefaultAction,
}

#[cfg(target_os = "windows")]
impl Press {
    pub(crate) fn operation(self) -> &'static str {
        match self {
            Self::Invoke => "Invoke",
            Self::LegacyDefaultAction => "DoDefaultAction",
        }
    }

    pub(crate) fn api(self) -> &'static str {
        match self {
            Self::Invoke => INVOKE_LABEL,
            Self::LegacyDefaultAction => LEGACY_LABEL,
        }
    }

    /// The element's enabled flag, read only for a Legacy press because only
    /// its refusal rule consults it.
    pub(crate) fn element_enabled(self, element: &UIAElement) -> Option<bool> {
        match self {
            Self::LegacyDefaultAction => read_one(element, TreeProperty::IsEnabled).flag(),
            Self::Invoke => None,
        }
    }

    /// Classifies a press that ran and failed. A Legacy press on an enabled
    /// element reports its refusal as an absent route, the same rule the
    /// synchronous Legacy writes apply, so the click chain moves on instead of
    /// stopping with an error. The press runs on a worker, so the refusal
    /// arrives as the worker's error rather than from a direct call.
    pub(crate) fn classify(
        self,
        failure: UiaFailure,
        element_enabled: Option<bool>,
    ) -> Result<bool, AdapterError> {
        match self {
            Self::LegacyDefaultAction => {
                classify_legacy_write(self.operation(), self.api(), failure, element_enabled)
            }
            Self::Invoke => crate::actions::mutation::classify_write_failure(
                self.operation(),
                self.api(),
                failure,
            ),
        }
    }
}

#[cfg(target_os = "windows")]
fn legacy_write(
    element: &UIAElement,
    api: &'static str,
    call: impl FnOnce(&UILegacyIAccessiblePattern) -> uiautomation::Result<()>,
) -> Result<bool, AdapterError> {
    let operation = api.trim_start_matches("LegacyIAccessible.");
    let pattern = match element.0.get_pattern::<UILegacyIAccessiblePattern>() {
        Ok(pattern) => pattern,
        Err(error) => return classify_write("get_pattern", api, &error),
    };
    match call(&pattern) {
        Ok(()) => classify_success(),
        Err(error) => classify_legacy_write(
            operation,
            api,
            failure_of(&error),
            read_one(element, TreeProperty::IsEnabled).flag(),
        ),
    }
}

#[cfg(test)]
#[path = "chain_tests.rs"]
mod tests;
