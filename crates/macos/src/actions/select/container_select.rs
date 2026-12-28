pub(crate) const SELECTED: &str = "AXSelected";

/// `AXOutline` and `AXTable` make `AXSelectedRows` writable; `AXList` and
/// `AXBrowser` columns make `AXSelectedChildren` writable; a spreadsheet
/// grid owns its cell selection through `AXSelectedCells` and refuses the
/// other two. Elements publish several names and accept only one, so each
/// write is verified by readback.
pub(crate) const SELECTION_ATTRIBUTES: [&str; 3] =
    ["AXSelectedRows", "AXSelectedChildren", "AXSelectedCells"];

/// Kept narrow so the settability probe never runs on generic containers.
pub(crate) fn role_activates_by_selection(role: &str) -> bool {
    matches!(
        role,
        "row" | "treeitem" | "cell" | "listitem" | "option" | "tab"
    )
}

/// A selection write is applied asynchronously: the application answers at
/// once and updates the attribute later. The wait is bounded by the budget the
/// write's result code earns and the caller's deadline.
pub(crate) fn settled_within(
    deadline: agent_desktop_core::Deadline,
    budget: std::time::Duration,
    mut holds: impl FnMut() -> bool,
) -> bool {
    let settle = deadline.capped(budget);
    loop {
        if holds() {
            return true;
        }
        if settle.is_expired() {
            return false;
        }
        std::thread::sleep(
            settle
                .remaining()
                .min(std::time::Duration::from_millis(imp::SELECTION_POLL_MS)),
        );
    }
}

/// Runs selection attempts until one delivers or raises an error that may have
/// mutated the app; only `not_delivered` failures may continue to later writes.
#[cfg(any(target_os = "macos", test))]
fn first_delivered<T>(
    attempts: impl IntoIterator<Item = T>,
    mut write: impl FnMut(
        T,
    ) -> Result<
        agent_desktop_core::DeliveryOutcome,
        agent_desktop_core::AdapterError,
    >,
) -> Result<agent_desktop_core::DeliveryOutcome, agent_desktop_core::AdapterError> {
    let mut first_failure = None;
    for attempt in attempts {
        match write(attempt) {
            Ok(agent_desktop_core::DeliveryOutcome::NotDelivered) => {}
            Ok(outcome) => return Ok(outcome),
            Err(error)
                if error.disposition == agent_desktop_core::DeliverySemantics::not_delivered() =>
            {
                first_failure.get_or_insert(error);
            }
            Err(error) => return Err(error),
        }
    }
    match first_failure {
        Some(error) => Err(error),
        None => Ok(agent_desktop_core::DeliveryOutcome::NotDelivered),
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use agent_desktop_core::{AdapterError, Deadline, DeliveryOutcome};
    use core_foundation::{array::CFArray, base::TCFType};

    use crate::tree::AXElement;

    use super::super::selection_write::write_and_read_back;
    use super::{SELECTED, SELECTION_ATTRIBUTES};

    const MAX_ANCESTOR_WALK: usize = 6;
    const MAX_SELECTION_READBACK: usize = 64;
    pub(crate) const SELECTION_POLL_MS: u64 = 25;

    /// Reading the subrole would add nothing: no subrole moves an element into
    /// or out of this set, because the ones that redefine a native role keep a
    /// row a row and a cell a cell.
    pub(crate) fn element_activates_by_selection(element: &AXElement, deadline: Deadline) -> bool {
        crate::tree::properties::attributes::copy_string_attr_result(element, "AXRole", deadline)
            .ok()
            .flatten()
            .is_some_and(|role| {
                super::role_activates_by_selection(crate::tree::roles::ax_role_and_subrole_to_str(
                    &role, None,
                ))
            })
    }

    /// Every write is verified by readback. Which element to select depends on
    /// what the target is: a label is a stand-in for the row around it, while a
    /// row or a cell is the selectable thing itself.
    pub(crate) fn select_within_container(
        element: &AXElement,
        deadline: Deadline,
    ) -> Result<DeliveryOutcome, AdapterError> {
        let direct = select_member_directly(element, deadline)?;
        if direct != DeliveryOutcome::NotDelivered {
            return Ok(direct);
        }
        if element_activates_by_selection(element, deadline)
            || advertises_own_selection(element, deadline)
        {
            return select_in_ancestor_containers(element, deadline);
        }
        climb_to_selectable_ancestor(element, deadline)
    }

    /// An element that reports `AXSelected` is a member of a collection, even
    /// when only the collection can write the selection, so it is the thing to
    /// select and never a stand-in for a larger element around it.
    fn advertises_own_selection(element: &AXElement, deadline: Deadline) -> bool {
        crate::tree::properties::attributes::copy_bool_attr_result(element, SELECTED, deadline)
            .is_ok_and(|selected| selected.is_some())
    }

    /// The target is selectable, so the search is for the container that owns
    /// its selection, never for a larger element to select instead. A
    /// spreadsheet keeps cell selection on the table two levels above the cell;
    /// selecting the row in between would answer a question nobody asked.
    fn select_in_ancestor_containers(
        element: &AXElement,
        deadline: Deadline,
    ) -> Result<DeliveryOutcome, AdapterError> {
        let mut container = element.clone();
        for _ in 0..MAX_ANCESTOR_WALK {
            let Some(parent) = parent_of(&container, deadline) else {
                return Ok(DeliveryOutcome::NotDelivered);
            };
            let outcome = select_member_in_container(&parent, element, deadline)?;
            if outcome != DeliveryOutcome::NotDelivered {
                return Ok(outcome);
            }
            container = parent;
        }
        Ok(DeliveryOutcome::NotDelivered)
    }

    /// Climbs from the target because the clickable label is usually a
    /// descendant of the selectable row.
    fn climb_to_selectable_ancestor(
        element: &AXElement,
        deadline: Deadline,
    ) -> Result<DeliveryOutcome, AdapterError> {
        let mut member = element.clone();
        for _ in 0..MAX_ANCESTOR_WALK {
            let Some(parent) = parent_of(&member, deadline) else {
                return Ok(DeliveryOutcome::NotDelivered);
            };
            let outcome = select_member_in_container(&parent, &member, deadline)?;
            if outcome != DeliveryOutcome::NotDelivered {
                return Ok(outcome);
            }
            member = parent;
            let direct = select_member_directly(&member, deadline)?;
            if direct != DeliveryOutcome::NotDelivered {
                return Ok(direct);
            }
        }
        Ok(DeliveryOutcome::NotDelivered)
    }

    fn select_member_directly(
        member: &AXElement,
        deadline: Deadline,
    ) -> Result<DeliveryOutcome, AdapterError> {
        if !crate::actions::ax_helpers::is_attr_settable(member, SELECTED, deadline)? {
            return Ok(DeliveryOutcome::NotDelivered);
        }
        let selected = || {
            crate::tree::properties::attributes::copy_bool_attr(member, SELECTED, deadline)
                == Some(true)
        };
        if selected() {
            return Ok(DeliveryOutcome::Satisfied);
        }
        write_and_read_back(
            member,
            SELECTED,
            core_foundation::boolean::CFBoolean::true_value().as_CFTypeRef(),
            deadline,
            |budget| super::settled_within(deadline, budget, selected),
        )
    }

    /// A collection may take its selection on an ancestor of the member, an
    /// icon inside the item that the collection lists. Only `not_delivered`
    /// failures continue to later candidates or attributes; any uncertain or
    /// delivered-but-unverified failure stops immediately.
    fn select_member_in_container(
        container: &AXElement,
        member: &AXElement,
        deadline: Deadline,
    ) -> Result<DeliveryOutcome, AdapterError> {
        let mut first_failure = None;
        for attribute in SELECTION_ATTRIBUTES {
            if !crate::actions::ax_helpers::is_attr_settable(container, attribute, deadline)? {
                continue;
            }
            let targets = selection_targets(container, member, deadline);
            if selection_contains(container, &targets, attribute, deadline) {
                return Ok(DeliveryOutcome::Satisfied);
            }
            match super::first_delivered(
                selection_candidates(container, member, deadline),
                |candidate| write_selection(container, &candidate, attribute, deadline),
            ) {
                Ok(DeliveryOutcome::NotDelivered) => {}
                Ok(outcome) => return Ok(outcome),
                Err(error)
                    if error.disposition
                        == agent_desktop_core::DeliverySemantics::not_delivered() =>
                {
                    first_failure.get_or_insert(error);
                }
                Err(error) => return Err(error),
            }
        }
        match first_failure {
            Some(error) => Err(error),
            None => Ok(DeliveryOutcome::NotDelivered),
        }
    }

    fn selection_candidates(
        container: &AXElement,
        member: &AXElement,
        deadline: Deadline,
    ) -> Vec<AXElement> {
        let mut candidates = vec![member.clone()];
        for _ in 0..MAX_ANCESTOR_WALK {
            match candidates.last().and_then(|last| parent_of(last, deadline)) {
                Some(parent)
                    if !crate::tree::properties::capabilities::same_element(&parent, container) =>
                {
                    candidates.push(parent)
                }
                _ => break,
            }
        }
        candidates
    }

    fn write_selection(
        container: &AXElement,
        member: &AXElement,
        attribute: &str,
        deadline: Deadline,
    ) -> Result<DeliveryOutcome, AdapterError> {
        let members = selection_array(member);
        write_and_read_back(
            container,
            attribute,
            members.as_CFTypeRef(),
            deadline,
            |budget| holds_selection(container, member, attribute, budget, deadline),
        )
    }

    /// `AXElement` does not implement `TCFType`, so the array is built through
    /// the CoreFoundation C API.
    fn selection_array(member: &AXElement) -> CFArray {
        let values = [member.0 as *const std::ffi::c_void];
        unsafe {
            let raw = core_foundation_sys::array::CFArrayCreate(
                std::ptr::null(),
                values.as_ptr(),
                1,
                &core_foundation_sys::array::kCFTypeArrayCallBacks,
            );
            CFArray::wrap_under_create_rule(raw)
        }
    }

    fn parent_of(element: &AXElement, deadline: Deadline) -> Option<AXElement> {
        crate::tree::properties::attributes::copy_element_attr_result(element, "AXParent", deadline)
            .ok()
            .flatten()
    }

    fn holds_selection(
        container: &AXElement,
        member: &AXElement,
        attribute: &str,
        budget: std::time::Duration,
        deadline: Deadline,
    ) -> bool {
        let targets = selection_targets(container, member, deadline);
        super::settled_within(deadline, budget, || {
            selection_contains(container, &targets, attribute, deadline)
        })
    }

    /// A container that selects rows reports the row around the cell that was
    /// written, so the member and the ancestors between it and the container
    /// all count as holding the selection.
    fn selection_targets(
        container: &AXElement,
        member: &AXElement,
        deadline: Deadline,
    ) -> Vec<AXElement> {
        let mut targets = vec![member.clone()];
        for _ in 0..crate::tree::properties::selection_owner::MAX_SELECTION_OWNER_DEPTH {
            match targets.last().and_then(|last| parent_of(last, deadline)) {
                Some(parent)
                    if !crate::tree::properties::capabilities::same_element(&parent, container) =>
                {
                    targets.push(parent)
                }
                _ => break,
            }
        }
        targets
    }

    fn selection_contains(
        container: &AXElement,
        targets: &[AXElement],
        attribute: &str,
        deadline: Deadline,
    ) -> bool {
        crate::tree::properties::attributes::copy_ax_array_prefix_result(
            container,
            attribute,
            MAX_SELECTION_READBACK,
            deadline,
        )
        .ok()
        .flatten()
        .is_some_and(|selected| {
            selected.iter().any(|entry| {
                targets.iter().any(|target| {
                    crate::tree::properties::capabilities::same_element(entry, target)
                })
            })
        })
    }
}

pub(crate) use imp::{element_activates_by_selection, select_within_container};

#[cfg(test)]
#[path = "container_select_tests.rs"]
mod tests;
