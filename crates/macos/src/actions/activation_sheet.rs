use crate::actions::activation_effect;
use crate::tree::{AXElement, surface_read};
use agent_desktop_core::{Deadline, DeliveryObservation, EffectWitness};

const SHEET_ANCESTOR_WALK: usize = 12;

/// A sheet that encloses an `AXOpen` target, kept with the window that owns it.
/// The sheet's own attributes become unreadable once it closes, so its absence
/// is read from the owner's children instead.
pub(crate) struct OwnedSheet {
    sheet: AXElement,
    owner: AXElement,
}

impl OwnedSheet {
    pub(crate) fn capture(element: &AXElement, action: &str, deadline: Deadline) -> Option<Self> {
        if action != "AXOpen" {
            return None;
        }

        Self::capture_with(
            element,
            |current| {
                surface_read::string(current, "AXRole", deadline)
                    .ok()
                    .flatten()
            },
            |current| {
                surface_read::element(current, "AXParent", deadline)
                    .ok()
                    .flatten()
            },
            |owner| surface_read::elements(owner, "AXChildren", deadline).ok(),
        )
    }

    fn capture_with(
        element: &AXElement,
        role: impl Fn(&AXElement) -> Option<String>,
        parent: impl Fn(&AXElement) -> Option<AXElement>,
        children: impl FnOnce(&AXElement) -> Option<Vec<AXElement>>,
    ) -> Option<Self> {
        let mut current = element.clone();
        for _ in 0..SHEET_ANCESTOR_WALK {
            if role(&current)? == "AXSheet" {
                let owner = parent(&current)?;
                if role(&owner)? != "AXWindow" {
                    return None;
                }
                let sheet = Self {
                    sheet: current,
                    owner,
                };
                return sheet
                    .present_with(children)
                    .filter(|present| *present)
                    .map(|_| sheet);
            }
            current = parent(&current)?;
        }
        None
    }

    pub(crate) fn closed(&self, deadline: Deadline) -> bool {
        self.closed_with(|owner| surface_read::elements(owner, "AXChildren", deadline).ok())
    }

    fn closed_with(&self, read: impl FnOnce(&AXElement) -> Option<Vec<AXElement>>) -> bool {
        self.present_with(read) == Some(false)
    }

    fn present_with(
        &self,
        read: impl FnOnce(&AXElement) -> Option<Vec<AXElement>>,
    ) -> Option<bool> {
        read(&self.owner).map(|children| {
            children
                .iter()
                .any(|child| crate::tree::same_element(child, &self.sheet))
        })
    }
}

/// What the adapter recorded before it performed an action, so a later read
/// can tell whether the action reached the application: the target's own
/// effect witness, and for `AXOpen` the sheet that encloses the target.
pub(crate) struct ActivationState {
    witness: Option<EffectWitness>,
    role: Option<String>,
    sheet: Option<OwnedSheet>,
}

impl ActivationState {
    pub(crate) fn capture(element: &AXElement, action: &str, deadline: Deadline) -> Self {
        let (witness, role) =
            match crate::actions::effect_witness::read_local_with_role(element, deadline) {
                Ok((witness, role)) => (Some(witness), role),
                Err(_) => (None, None),
            };
        Self {
            witness,
            role,
            sheet: OwnedSheet::capture(element, action, deadline),
        }
    }

    /// The target role read with the witness, when it was readable.
    pub(crate) fn role(&self) -> Option<&str> {
        self.role.as_deref()
    }

    /// A sheet read as gone from its owning window is a strong observation:
    /// the action removed the surface that held its own target.
    pub(crate) fn changed_now(
        &self,
        element: &AXElement,
        deadline: Deadline,
    ) -> Option<DeliveryObservation> {
        if self
            .sheet
            .as_ref()
            .is_some_and(|sheet| sheet.closed(deadline))
        {
            return Some(DeliveryObservation::Verified);
        }
        activation_effect::changed_now(&self.witness, element, deadline)
    }

    pub(crate) fn settled_change(
        &self,
        element: &AXElement,
        deadline: Deadline,
    ) -> Option<DeliveryObservation> {
        activation_effect::settled_within(
            self.witness.is_some() || self.sheet.is_some(),
            deadline,
            |slice| self.changed_now(element, slice),
        )
    }
}

#[cfg(test)]
#[path = "activation_sheet_tests.rs"]
mod tests;
