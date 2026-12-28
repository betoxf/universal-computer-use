//! A snapshot of a long table or outline reads only the rows on screen plus any
//! `AXHeader`, keeping each row's native index. Tables whose rows all fit on
//! screen are read through normal children instead.

use super::{
    child_read::ChildRead, child_read_budget::ChildReadBudget, child_source::ChildIndices,
};
use crate::tree::AXElement;
use agent_desktop_core::Deadline;

const ROW_CONTAINERS: [&str; 2] = ["AXTable", "AXOutline"];

/// The most elements a list may hold to be read whole for a caller that
/// searches snapshots. A ref takes some 600 bytes of the refmap's 1 MB, so this
/// leaves a quarter of them to the rest of the window.
const MOST_ELEMENTS: usize = 1_200;
const MOST_IN_A_ROW: usize = 64;

fn fits_whole(rows: usize, elements_in_a_row: usize) -> bool {
    rows.saturating_mul(elements_in_a_row) <= MOST_ELEMENTS
}

/// Where an `AXHeader` was proven to sit among the container's `AXChildren`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeaderSlot {
    BeforeRows,
    AfterRows(usize),
}

/// Table index of the first shown row when the shown rows form a strict subset
/// run inside `total`. Returns `None` when every row is already visible.
pub(crate) fn window_offset(
    first: usize,
    last: usize,
    shown: usize,
    total: usize,
) -> Option<usize> {
    let run = last.checked_sub(first)?.checked_add(1)?;
    (shown > 0 && run == shown && shown < total && first.checked_add(shown)? <= total)
        .then_some(first)
}

/// The source index each shown element maps to, including a located header.
/// `first` is the table index of the first shown row and `shown_rows` counts the
/// rows before the header is inserted.
pub(crate) fn child_indices(
    first: usize,
    shown_rows: usize,
    header: Option<HeaderSlot>,
) -> ChildIndices {
    let shift = |offset: usize| first.saturating_add(offset);
    match header {
        None => ChildIndices::Contiguous(first),
        Some(HeaderSlot::BeforeRows) => {
            let mut indices = Vec::with_capacity(shown_rows + 1);
            indices.push(0);
            indices.extend((1..=shown_rows).map(shift));
            ChildIndices::Explicit(indices)
        }
        Some(HeaderSlot::AfterRows(index)) => {
            let mut indices: Vec<usize> = (0..shown_rows).map(shift).collect();
            indices.push(index);
            ChildIndices::Explicit(indices)
        }
    }
}

/// Return the native row total separately. AXChildren also counts headers and columns.
#[cfg(target_os = "macos")]
pub(crate) fn read(
    element: &AXElement,
    role: Option<&str>,
    budget: ChildReadBudget,
    enabled: bool,
    deadline: Deadline,
) -> Option<(ChildRead, usize)> {
    use super::child_source_availability::ChildSourceAvailability::Available;
    if !enabled || budget.max_elements == 0 || !role.is_some_and(|r| ROW_CONTAINERS.contains(&r)) {
        return None;
    }
    let mut shown =
        super::child_read::read_attribute_children(element, "AXVisibleRows", budget, deadline);
    if shown.source_availability != Available || !shown.complete || shown.truncated() {
        return None;
    }
    let count_only = ChildReadBudget {
        max_elements: 0,
        boundary: false,
    };
    let rows = super::child_read::read_attribute_children(element, "AXRows", count_only, deadline);
    if rows.source_availability != Available || !rows.complete {
        return None;
    }
    let children =
        super::child_read::read_attribute_children(element, "AXChildren", count_only, deadline);
    if children.source_availability != Available || !children.complete {
        return None;
    }
    if crate::system::caller::SEARCHES_SNAPSHOTS
        && fits_whole(rows.total_count, elements_in_a_row(&shown, deadline))
    {
        return None;
    }
    let index = |row: Option<&AXElement>| {
        let value = crate::tree::properties::grid_position::read_count(row?, "AXIndex", deadline)?;
        usize::try_from(value).ok()
    };
    let (first, last) = (
        index(shown.elements.first())?,
        index(shown.elements.last())?,
    );
    let start = window_offset(first, last, shown.elements.len(), rows.total_count)?;
    let shown_first = shown.elements.first()?;
    let shown_rows = shown.elements.len();
    let total_count = children.total_count.max(rows.total_count);
    let header = crate::tree::properties::attributes::copy_element_attr_result(
        element, "AXHeader", deadline,
    )
    .ok()?;
    let child_at = |index: usize| {
        let mut elements = super::child_read::read_child_at(element, role, index, deadline)
            .elements
            .into_iter();
        elements.next().filter(|_| elements.next().is_none())
    };
    let same = |index: usize, target: &AXElement| {
        index < children.total_count
            && child_at(index).is_some_and(|found| crate::tree::same_element(&found, target))
    };
    let (row_start, slot) = if same(start, shown_first) {
        let after = header.as_ref().and_then(|header| {
            [children.total_count.checked_sub(1), Some(rows.total_count)]
                .into_iter()
                .flatten()
                .find(|&candidate| candidate > last && same(candidate, header))
                .map(HeaderSlot::AfterRows)
        });
        (start, after)
    } else if let (Some(header_el), Some(next)) = (header.as_ref(), start.checked_add(1))
        && same(0, header_el)
        && same(next, shown_first)
    {
        (next, Some(HeaderSlot::BeforeRows))
    } else {
        return None;
    };
    match (header, slot) {
        (Some(header), Some(slot))
            if shown_rows < budget.max_elements && shown_rows + 1 < total_count =>
        {
            match slot {
                HeaderSlot::BeforeRows => shown.elements.insert(0, header),
                HeaderSlot::AfterRows(_) => shown.elements.push(header),
            }
            shown.source_indices = child_indices(start, shown_rows, Some(slot));
        }
        _ => shown.source_indices = ChildIndices::Contiguous(row_start),
    }
    shown.total_count = total_count;
    shown.status.attempts += rows.status.attempts + children.status.attempts + 2;
    Some((shown, rows.total_count))
}

/// What the longer of the first and the last shown row holds, itself included:
/// the first one can be a heading without cells.
#[cfg(target_os = "macos")]
fn elements_in_a_row(shown: &ChildRead, deadline: Deadline) -> usize {
    let count = |row: Option<&AXElement>| {
        let mut unread: Vec<AXElement> = row.cloned().into_iter().collect();
        let mut seen = 0;
        while let Some(element) = unread.pop()
            && seen < MOST_IN_A_ROW
        {
            seen += 1;
            unread.extend(
                super::child_read::read_attribute_children(
                    &element,
                    "AXChildren",
                    MOST_IN_A_ROW,
                    deadline,
                )
                .elements,
            );
        }
        seen
    };
    count(shown.elements.first()).max(count(shown.elements.last()))
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn read(
    _element: &AXElement,
    _role: Option<&str>,
    _budget: ChildReadBudget,
    _enabled: bool,
    _deadline: Deadline,
) -> Option<(ChildRead, usize)> {
    None
}

#[cfg(test)]
#[path = "visible_rows_tests.rs"]
mod tests;
