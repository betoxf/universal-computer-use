use agent_desktop_core::{AdapterError, Deadline};

pub(crate) const MENU_OPEN_LADDER: [&str; 3] = ["AXPress", "AXShowMenu", "AXOpen"];

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use crate::actions::activation_sheet::ActivationState;
    use crate::actions::{activation_effect, ax_mutation};
    use crate::tree::properties::ax_ipc;
    use crate::tree::{AXElement, shell_surface};
    use agent_desktop_core::{DeliveryObservation, DeliveryOutcome, DeliverySemantics};
    use ax_mutation::PerformSignal;
    use core_foundation::{base::TCFType, string::CFString};

    /// Decides delivery from what the application did, not what it claimed.
    /// Unadvertised actions are never performed, because a responder can answer
    /// `kAXErrorSuccess` to an action it never published and never ran. Only an
    /// uninformative code needs the settle poll to decide delivery at all; a
    /// reported success is already delivered, so observing it merely upgrades
    /// the report to verified and must not cost the caller a wait.
    pub(crate) fn perform_observed_action(
        el: &AXElement,
        name: &str,
        deadline: Deadline,
    ) -> Result<DeliveryOutcome, AdapterError> {
        if advertises_action(el, name, deadline) == Some(false) {
            return Ok(DeliveryOutcome::NotDelivered);
        }
        let before = ActivationState::capture(el, name, deadline);
        let status_item = name == "AXPress"
            && shell_surface::is_status_item_role(before.role())
            && shell_surface::is_status_item(el, deadline);
        let before_ids = status_item
            .then(|| shell_surface::status_item_surface_ids(el, deadline))
            .flatten();
        let action = CFString::new(name);
        let error = ax_ipc::perform_action(el, action.as_concrete_TypeRef(), deadline)?;
        let signal = match ax_mutation::classify_perform(name, error) {
            Ok(signal) => signal,
            Err(failure) if failure.disposition == DeliverySemantics::uncertain() => {
                return ax_mutation::settle_uninformative_perform(
                    name,
                    error,
                    before.settled_change(el, deadline),
                )
                .map_err(|_| failure);
            }
            Err(failure) => return Err(failure),
        };
        match signal {
            PerformSignal::ReportedUnsupported => Ok(DeliveryOutcome::NotDelivered),
            PerformSignal::ReportedDelivered => {
                let settled = match before.changed_now(el, deadline) {
                    None if status_item => before_ids.as_deref().map_or_else(
                        || before.settled_change(el, deadline),
                        |ids| settle_status_item(el, Some(ids), deadline),
                    ),
                    observed => observed,
                };
                Ok(DeliveryOutcome::Delivered(
                    settled.unwrap_or(DeliveryObservation::Unverified),
                ))
            }
            PerformSignal::Uninformative => Ok(ax_mutation::unwitnessed_perform_outcome(
                before.settled_change(el, deadline),
            )),
        }
    }

    /// Verified when the element presents a surface id its baseline did not.
    fn settle_status_item(
        el: &AXElement,
        before: Option<&[String]>,
        deadline: Deadline,
    ) -> Option<DeliveryObservation> {
        activation_effect::settled_within(before.is_some(), deadline, |slice| {
            let after = shell_surface::status_item_surface_ids(el, slice)?;
            shell_surface::has_new_surface_id(before?, &after)
                .then_some(DeliveryObservation::Verified)
        })
    }

    /// Clicks a status item and waits for its panel, verifying a new surface id.
    pub(crate) fn click_status_item(
        el: &AXElement,
        deadline: Deadline,
        click: impl FnOnce() -> Result<(), AdapterError>,
    ) -> Result<DeliveryOutcome, AdapterError> {
        let before = shell_surface::status_item_surface_ids(el, deadline);
        click()?;
        Ok(DeliveryOutcome::Delivered(
            settle_status_item(el, before.as_deref(), deadline)
                .unwrap_or(DeliveryObservation::Unverified),
        ))
    }

    pub(crate) fn advertises_action(
        el: &AXElement,
        name: &str,
        deadline: Deadline,
    ) -> Option<bool> {
        let mut usage = crate::tree::observation_usage::ObservationUsage::with_defaults();
        let read = crate::tree::properties::capabilities::copy_action_names_with_status(
            el, deadline, &mut usage,
        );
        let absent = crate::tree::properties::ax_absence::is_absent_action_error;
        read.value
            .map(|actions| actions.iter().any(|action| action == name))
            .or_else(|| read.error.filter(|error| absent(*error)).map(|_| false))
    }
}

pub(crate) use imp::{advertises_action, click_status_item, perform_observed_action};
