use super::PointerDelivery;
use crate::actions::action::Action;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ActionabilityRequirements {
    pub(crate) visible: bool,
    pub(crate) stable: bool,
    pub(crate) enabled: bool,
    pub(crate) editable: bool,
    pub(crate) receives_events: bool,
}

impl ActionabilityRequirements {
    pub(crate) fn for_action(action: &Action) -> Self {
        let pointer_target = Self {
            visible: true,
            stable: true,
            enabled: true,
            editable: false,
            receives_events: true,
        };
        let keyboard_only = Self {
            visible: false,
            stable: false,
            enabled: false,
            editable: false,
            receives_events: false,
        };
        match action {
            Action::Click | Action::DoubleClick | Action::RightClick | Action::TripleClick => {
                pointer_target
            }
            Action::Hover | Action::Drag(_) => Self {
                enabled: false,
                ..pointer_target
            },
            Action::SetValue(_) | Action::TypeText(_) | Action::Clear => Self {
                stable: false,
                editable: true,
                receives_events: false,
                ..pointer_target
            },
            Action::Select(_) => Self {
                stable: false,
                receives_events: false,
                ..pointer_target
            },
            Action::Expand
            | Action::Collapse
            | Action::Toggle
            | Action::Check
            | Action::Uncheck
            | Action::Scroll(_, _) => Self {
                receives_events: false,
                ..pointer_target
            },
            Action::ScrollTo => keyboard_only,
            Action::SetFocus | Action::PressKey(_) | Action::KeyDown(_) | Action::KeyUp(_) => {
                keyboard_only
            }
        }
    }

    pub(crate) fn pointer_delivery(
        &self,
        action: &Action,
        available_actions: &[String],
        policy: crate::InteractionPolicy,
    ) -> PointerDelivery {
        if !self.receives_events {
            return PointerDelivery::NotApplicable;
        }
        if policy.is_headed() && action.headed_focus().uses_cursor() {
            PointerDelivery::Physical
        } else if crate::actions::capability::supports_direct_semantic_pointer_delivery(
            action,
            available_actions,
        ) {
            PointerDelivery::Semantic
        } else {
            PointerDelivery::Physical
        }
    }

    /// Whether visibility must be proven from pointer bounds. Strictly headless
    /// semantic delivery (AXPress/AXShowMenu, or an advertised editable-text
    /// capability) does not use a pointer, so closed-menu items and editors
    /// without usable bounds stay actionable. The visibility gate applies this
    /// only to targets that report bounds but no owning window (`offscreen`
    /// unknown), the shape macOS closed-menu items have: a zero-size control
    /// inside a known window still needs bounds. A separately proven nonspatial
    /// protocol target needs complete live state instead of geometry. Explicit
    /// hidden/offscreen state still gates both. Headed pointer
    /// paths keep the geometry requirement, but an action typed through the
    /// keyboard never uses a pointer: a Wayland field reports no bounds, and
    /// waiting for one that can never arrive spends the whole budget on a
    /// check the session cannot answer. An action the node's own capability
    /// advertises is served without a pointer under any policy, so a caller
    /// that passes `--headed` for consent and focus never demands screen
    /// bounds the session cannot report.
    pub(crate) fn requires_geometry(
        &self,
        request: &crate::ActionRequest,
        available_actions: &[String],
    ) -> bool {
        if request.action.delivered_by_keyboard() {
            return false;
        }
        let advertised = crate::actions::capability::contains_any(
            available_actions,
            crate::actions::capability::for_action(&request.action),
        );
        if !self.receives_events {
            return !advertised;
        }
        if request.policy != crate::InteractionPolicy::headless() {
            return true;
        }
        let direct_pointer = crate::actions::capability::supports_direct_semantic_pointer_delivery(
            &request.action,
            available_actions,
        );
        let direct_text = self.editable
            && crate::actions::capability::contains_any(
                available_actions,
                crate::actions::capability::for_action(&request.action),
            );
        !(direct_pointer || direct_text)
    }

    /// Whether an action reaches its target without a pointer: the
    /// delivery is semantic (a click through an advertised verb) or the
    /// action's own capability is advertised, and no cursor or hit test is
    /// involved. Headed, hover, drag and a click with no semantic verb are
    /// pointer-delivered and never qualify, and a hit test needs the bounds
    /// its pointer aims at.
    pub(crate) fn delivered_without_pointer(
        &self,
        request: &crate::ActionRequest,
        available_actions: &[String],
        pointer_delivery: PointerDelivery,
    ) -> bool {
        match pointer_delivery {
            PointerDelivery::Physical => false,
            PointerDelivery::Semantic => true,
            PointerDelivery::NotApplicable => crate::actions::capability::contains_any(
                available_actions,
                crate::actions::capability::for_action(&request.action),
            ),
        }
    }

    pub(crate) fn requires_stability(&self, pointer_delivery: PointerDelivery) -> bool {
        self.stable && !matches!(pointer_delivery, PointerDelivery::Semantic)
    }
}

#[cfg(test)]
#[path = "requirements_tests.rs"]
mod tests;
