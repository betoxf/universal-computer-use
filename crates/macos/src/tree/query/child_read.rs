use crate::tree::AXElement;
use agent_desktop_core::Deadline;

use super::{
    child_page::{
        PrefixReadError, is_absent_for_read, is_absent_leaf_prefix, is_leaf_children_read,
        read_paged_prefix,
    },
    child_read_status::ChildReadStatus,
    child_source::ChildIndices,
    child_source_availability::ChildSourceAvailability,
};

pub(crate) struct ChildRead {
    pub(crate) elements: Vec<AXElement>,
    pub(crate) total_count: usize,
    pub(crate) complete: bool,
    pub(crate) source_indices: ChildIndices,
    pub(crate) source_availability: ChildSourceAvailability,
    pub(crate) prefix_certain: bool,
    pub(crate) status: ChildReadStatus,
}

impl ChildRead {
    pub(crate) fn empty(complete: bool) -> Self {
        Self {
            elements: Vec::new(),
            total_count: 0,
            complete,
            source_indices: ChildIndices::Contiguous(0),
            source_availability: if complete {
                ChildSourceAvailability::Available
            } else {
                ChildSourceAvailability::Unknown
            },
            prefix_certain: complete,
            status: ChildReadStatus::default(),
        }
    }

    fn failed(status: ChildReadStatus) -> Self {
        Self {
            status,
            ..Self::empty(false)
        }
    }

    pub(crate) fn unavailable(status: ChildReadStatus) -> Self {
        Self {
            source_availability: ChildSourceAvailability::Unavailable,
            status,
            ..Self::empty(true)
        }
    }

    fn indexed(
        mut elements: Vec<AXElement>,
        initial_count: usize,
        index: usize,
        final_count: Result<usize, i32>,
        mut status: ChildReadStatus,
    ) -> Self {
        let Ok(final_count) = final_count else {
            return Self::failed(status);
        };
        status.count_changed |= initial_count != final_count;
        let expected = usize::from(index < initial_count);
        let complete = !status.count_changed && elements.len() == expected;
        elements.truncate(expected);
        Self {
            elements,
            total_count: final_count,
            complete,
            source_indices: ChildIndices::Contiguous(0),
            source_availability: ChildSourceAvailability::Available,
            prefix_certain: complete,
            status,
        }
    }

    pub(crate) fn truncated(&self) -> bool {
        self.elements.len() < self.total_count
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::super::{
        child_page::copy_page, child_read_budget::ChildReadBudget,
        child_read_telemetry as telemetry,
    };
    use super::*;
    use crate::tree::properties::ax_absence;
    use core_foundation::{base::TCFType, string::CFString};

    const CHILD_PAGE_SIZE: usize = 128;

    pub(crate) fn read_children(
        element: &AXElement,
        role: Option<&str>,
        budget: ChildReadBudget,
        deadline: Deadline,
    ) -> ChildRead {
        super::super::child_source::read_resilient(
            crate::tree::properties::element::child_attributes(role),
            deadline,
            |attribute| read_attribute_children_for(element, attribute, role, budget, deadline),
        )
    }

    pub(crate) fn read_child_at(
        element: &AXElement,
        role: Option<&str>,
        index: usize,
        deadline: Deadline,
    ) -> ChildRead {
        super::super::child_source::read_resilient(
            crate::tree::properties::element::child_attributes(role),
            deadline,
            |attribute| read_attribute_child_at_for(element, attribute, role, index, deadline),
        )
    }

    pub(crate) fn read_attribute_children(
        element: &AXElement,
        attribute: &str,
        budget: impl Into<ChildReadBudget>,
        deadline: Deadline,
    ) -> ChildRead {
        read_attribute_children_for(element, attribute, None, budget, deadline)
    }

    fn read_attribute_children_for(
        element: &AXElement,
        attribute: &str,
        role: Option<&str>,
        budget: impl Into<ChildReadBudget>,
        deadline: Deadline,
    ) -> ChildRead {
        let budget = budget.into();
        let (max_elements, boundary) = (budget.max_elements, budget.boundary);
        let count_deadline = super::super::child_read_budget::count_deadline(boundary, deadline);
        let mut status = ChildReadStatus::default();
        if check_deadline(deadline, &mut status).is_err() {
            return ChildRead::failed(status);
        }
        status.attempts += 1;
        let count = match child_count(element, attribute, count_deadline) {
            Ok(count) => count,
            Err(error) if is_absent_for_read(attribute, role, error) => {
                return ChildRead::unavailable(status);
            }
            Err(error) => {
                telemetry::record(&mut status, attribute, "initial_count", error, None);
                return read_without_count(
                    element,
                    (attribute, role),
                    max_elements,
                    deadline,
                    status,
                );
            }
        };
        let requested = count.min(max_elements);
        let mut complete = true;
        let mut elements = match read_prefix(element, attribute, requested, deadline, &mut status) {
            Ok(elements) => elements,
            Err(error) if is_absent_leaf_prefix(attribute, role, count, error) => {
                return ChildRead::unavailable(status);
            }
            Err(error) => {
                telemetry::record(&mut status, attribute, "prefix", error.error, Some(count));
                complete = false;
                Vec::new()
            }
        };
        complete &= elements.len() == requested;
        let final_count = if super::super::child_read_plan::needs_recount(requested) {
            match stable_count(element, attribute, deadline, &mut status) {
                Ok(final_count) => final_count,
                Err(error) => {
                    telemetry::record(&mut status, attribute, "stable_count", error, Some(count));
                    complete = false;
                    count
                }
            }
        } else {
            count
        };
        if count != final_count {
            status.count_changed = true;
            complete = false;
            elements.truncate(final_count);
        }
        ChildRead {
            elements,
            total_count: final_count,
            complete,
            source_indices: ChildIndices::Contiguous(0),
            source_availability: ChildSourceAvailability::Available,
            prefix_certain: complete,
            status,
        }
    }

    fn read_attribute_child_at_for(
        element: &AXElement,
        attribute: &str,
        role: Option<&str>,
        index: usize,
        deadline: Deadline,
    ) -> ChildRead {
        let mut status = ChildReadStatus::default();
        if check_deadline(deadline, &mut status).is_err() {
            return ChildRead::failed(status);
        }
        status.attempts += 1;
        let initial_count = match child_count(element, attribute, deadline) {
            Ok(count) => count,
            Err(error) if is_absent_for_read(attribute, role, error) => {
                return ChildRead::unavailable(status);
            }
            Err(error) => {
                telemetry::record(&mut status, attribute, "initial_count", error, None);
                return ChildRead::failed(status);
            }
        };
        let elements = if index < initial_count {
            status.attempts += 1;
            match copy_page(element, attribute, index, 1, deadline) {
                Ok(elements) => elements,
                Err(error)
                    if initial_count == 1
                        && index == 0
                        && is_leaf_children_read(attribute, role)
                        && ax_absence::is_absent_attribute_error(error) =>
                {
                    return ChildRead::unavailable(status);
                }
                Err(error) => {
                    telemetry::record(
                        &mut status,
                        attribute,
                        "indexed_child",
                        error,
                        Some(initial_count),
                    );
                    Vec::new()
                }
            }
        } else {
            Vec::new()
        };
        if index < initial_count && elements.is_empty() {
            status.cursor_stalled = true;
        }
        let final_count = stable_count(element, attribute, deadline, &mut status);
        if let Err(error) = final_count {
            telemetry::record(
                &mut status,
                attribute,
                "stable_count",
                error,
                Some(initial_count),
            );
        }
        ChildRead::indexed(elements, initial_count, index, final_count, status)
    }

    /// A responder can serve the values of an attribute while failing to answer
    /// its count inside the count budget — Xcode does this for `AXWindows`. The
    /// count is only an optimisation, so a short read still proves the elements
    /// it returned; only a full page leaves the tail unknown.
    pub(super) fn read_without_count(
        element: &AXElement,
        target: (&str, Option<&str>),
        max_elements: usize,
        deadline: Deadline,
        mut status: ChildReadStatus,
    ) -> ChildRead {
        let (attribute, role) = target;
        if max_elements == 0 {
            return ChildRead::failed(status);
        }
        let elements = match read_prefix(element, attribute, max_elements, deadline, &mut status) {
            Ok(elements) => elements,
            Err(error) => {
                if !error.had_progress && is_absent_for_read(attribute, role, error.error) {
                    return ChildRead::unavailable(status);
                }
                telemetry::record(&mut status, attribute, "prefix", error.error, None);
                return ChildRead::failed(status);
            }
        };
        let saturated = elements.len() == max_elements;
        ChildRead {
            total_count: elements.len() + usize::from(saturated),
            elements,
            complete: !saturated,
            source_indices: ChildIndices::Contiguous(0),
            source_availability: ChildSourceAvailability::Available,
            prefix_certain: !saturated,
            status,
        }
    }

    fn child_count(element: &AXElement, attribute: &str, deadline: Deadline) -> Result<usize, i32> {
        let attribute = CFString::new(attribute);
        crate::tree::properties::ax_ipc::attribute_value_count(
            element,
            attribute.as_concrete_TypeRef(),
            deadline,
        )
    }

    fn read_prefix(
        element: &AXElement,
        attribute: &str,
        requested: usize,
        deadline: Deadline,
        status: &mut ChildReadStatus,
    ) -> Result<Vec<AXElement>, PrefixReadError> {
        let result = read_paged_prefix(requested, CHILD_PAGE_SIZE, |index, page_len| {
            check_deadline(deadline, status)
                .map_err(|_| accessibility_sys::kAXErrorCannotComplete)?;
            status.attempts += 1;
            copy_page(element, attribute, index, page_len, deadline)
        })?;
        status.cursor_stalled |= result.stalled;
        Ok(result.elements)
    }

    fn stable_count(
        element: &AXElement,
        attribute: &str,
        deadline: Deadline,
        status: &mut ChildReadStatus,
    ) -> Result<usize, i32> {
        check_deadline(deadline, status).map_err(|_| accessibility_sys::kAXErrorCannotComplete)?;
        status.attempts += 1;
        child_count(element, attribute, deadline)
    }

    fn check_deadline(deadline: Deadline, status: &mut ChildReadStatus) -> Result<(), ()> {
        crate::tree::locator_deadline::remaining(deadline)
            .map(|_| ())
            .map_err(|_| {
                status.health.deadline_exhausted = 1;
            })
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::super::child_read_budget::ChildReadBudget;
    use super::*;

    pub(crate) fn read_children(
        _element: &AXElement,
        _role: Option<&str>,
        _budget: ChildReadBudget,
        _deadline: Deadline,
    ) -> ChildRead {
        ChildRead::empty(true)
    }

    pub(crate) fn read_attribute_children(
        _element: &AXElement,
        _attribute: &str,
        _budget: impl Into<ChildReadBudget>,
        _deadline: Deadline,
    ) -> ChildRead {
        ChildRead::empty(true)
    }

    pub(crate) fn read_child_at(
        _element: &AXElement,
        _role: Option<&str>,
        _index: usize,
        _deadline: Deadline,
    ) -> ChildRead {
        ChildRead::empty(true)
    }
}

pub(crate) use imp::{read_attribute_children, read_child_at, read_children};

#[cfg(all(test, target_os = "macos"))]
#[path = "child_read_tests.rs"]
mod tests;
