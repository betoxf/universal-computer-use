//! Where an element sits in its own process's extras menu bar. macOS does not
//! chain a status item to the bar through `AXParent`: the chain climbs to the
//! window the bar is drawn in. The bar is read downward instead, and the item is
//! the one it holds. A branch that cannot be read, and a scan that runs out of
//! depth or nodes, leaves the question open rather than answering "not here", so
//! a caller deciding what the user may see fails closed on it.

use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, ErrorCode};

use super::shell_surface::{self, StatusItemPlacement};
use super::{
    AXElement, properties::attributes, properties::ax_ipc, properties::element::element_for_pid,
    surface_read,
};

/// Nodes one scan may read before it reports itself incomplete.
const MAX_SCAN_NODES: usize = 256;

/// What a scan of the extras bar proved about one element.
#[derive(Debug)]
pub(crate) enum StatusItemProbe {
    Found(StatusItemPlacement),
    NotFound,
    Incomplete(&'static str),
}

impl StatusItemProbe {
    /// The placement, or `None` only when the scan proved there is none.
    pub(crate) fn placement(self) -> Result<Option<StatusItemPlacement>, AdapterError> {
        match self {
            Self::Found(placement) => Ok(Some(placement)),
            Self::NotFound => Ok(None),
            Self::Incomplete(scan) => Err(incomplete(scan)),
        }
    }
}

/// Scans the extras bar the element's own process presents. `role` is the
/// element's already-read role; a caller that has none passes `None` and the
/// probe reads it. A role that cannot be read is an incomplete scan, so a
/// missing role is never answered as "not a status item".
pub(crate) fn probe(
    element: &AXElement,
    role: Option<&str>,
    deadline: Deadline,
) -> Result<StatusItemProbe, AdapterError> {
    let owned;
    let role = match role {
        Some(role) => role,
        None => {
            owned = surface_read::string(element, "AXRole", deadline)?
                .ok_or_else(|| incomplete("role_unknown"))?;
            owned.as_str()
        }
    };
    if !shell_surface::is_status_item_role(Some(role)) {
        return Ok(StatusItemProbe::NotFound);
    }
    let pid = ax_ipc::pid(element, deadline)
        .map_err(|error| surface_read::map_error("AXUIElementGetPid", error))?;
    let Some(bar) = extras_bar(pid, deadline)? else {
        return Ok(StatusItemProbe::NotFound);
    };
    scan(
        &bar,
        element,
        &mut |node, limit| {
            surface_read::answered_elements_bounded(node, "AXChildren", limit, deadline)
        },
        &mut |node| is_wrapper(node, deadline),
        super::same_element,
    )
}

/// The application's extras menu bar. Only the answers that say the attribute is
/// not there are absence; a read that failed is an error, so the caller fails
/// closed instead of reading "no bar" into a transport failure.
fn extras_bar(pid: i32, deadline: Deadline) -> Result<Option<AXElement>, AdapterError> {
    let app = element_for_pid(pid);
    attributes::set_messaging_timeout(&app, deadline)?;
    surface_read::ensure_before_deadline(deadline)?;
    match attributes::copy_element_attr_answered_result(&app, "AXExtrasMenuBar", deadline) {
        Ok(bar) => Ok(bar),
        Err(error) if is_absent_attribute(error) => Ok(None),
        Err(error) => Err(surface_read::map_error("AXExtrasMenuBar", error)),
    }
}

fn is_absent_attribute(error: i32) -> bool {
    matches!(
        error,
        accessibility_sys::kAXErrorAttributeUnsupported
            | accessibility_sys::kAXErrorNoValue
            | accessibility_sys::kAXErrorNotImplemented
    )
}

/// Whether the node is one of the grouping wrappers the bar nests items in. A
/// role that cannot be read is an error, never "not a wrapper": skipping the
/// subtree would answer "not a status item" for an item inside it.
fn is_wrapper(node: &AXElement, deadline: Deadline) -> Result<bool, AdapterError> {
    let role = surface_read::string(node, "AXRole", deadline)?;
    role.map(|role| shell_surface::is_grouping_wrapper(Some(role.as_str())))
        .ok_or_else(|| incomplete("role_unknown"))
}

/// Walks the bar downward carrying the ancestor path of each node it opens, so a
/// node that reappears under itself is a cycle rather than a second chance at
/// the target. Every fetch is asked for one child more than the scan can still
/// hold, so a list that does not fit is refused before any of it is queued, and
/// a wrapper at the depth cap leaves the question open.
fn scan<T: Clone>(
    bar: &T,
    element: &T,
    children: &mut impl FnMut(&T, usize) -> Result<Vec<T>, AdapterError>,
    is_wrapper: &mut impl FnMut(&T) -> Result<bool, AdapterError>,
    same: impl Fn(&T, &T) -> bool,
) -> Result<StatusItemProbe, AdapterError> {
    let mut planned = 0_usize;
    let mut pending: Vec<(T, StatusItemPlacement, usize, Vec<T>)> = Vec::new();
    let roots = children(bar, allowance(planned) + 1)?;
    let queued = enqueue(
        &mut pending,
        roots,
        StatusItemPlacement::Direct,
        0,
        std::slice::from_ref(bar),
        &mut planned,
    )?;
    if !queued {
        return Ok(StatusItemProbe::Incomplete("node_budget"));
    }
    let mut truncated = None;
    while let Some((node, placement, depth, ancestors)) = pending.pop() {
        if ancestors.iter().any(|ancestor| same(ancestor, &node)) {
            return Ok(StatusItemProbe::Incomplete("cycle"));
        }
        if same(&node, element) {
            return Ok(StatusItemProbe::Found(placement));
        }
        if !is_wrapper(&node)? {
            continue;
        }
        if depth == shell_surface::MAX_GROUP_DEPTH {
            truncated.get_or_insert("depth");
            continue;
        }
        let mut path = ancestors;
        path.push(node.clone());
        let batch = children(&node, allowance(planned) + 1)?;
        let queued = enqueue(
            &mut pending,
            batch,
            StatusItemPlacement::Grouped,
            depth + 1,
            &path,
            &mut planned,
        )?;
        if !queued {
            return Ok(StatusItemProbe::Incomplete("node_budget"));
        }
    }
    Ok(truncated.map_or(StatusItemProbe::NotFound, StatusItemProbe::Incomplete))
}

/// How many more nodes the scan can still hold.
fn allowance(planned: usize) -> usize {
    MAX_SCAN_NODES.saturating_sub(planned)
}

/// Queues one batch under `ancestors`. Answers whether it fit: a batch larger
/// than the node budget left is never queued, so neither the queued work nor the
/// ancestor paths it would clone can grow past `MAX_SCAN_NODES`.
fn enqueue<T: Clone>(
    pending: &mut Vec<(T, StatusItemPlacement, usize, Vec<T>)>,
    batch: Vec<T>,
    placement: StatusItemPlacement,
    depth: usize,
    ancestors: &[T],
    planned: &mut usize,
) -> Result<bool, AdapterError> {
    if batch.len() > allowance(*planned) {
        return Ok(false);
    }
    *planned += batch.len();
    let path = ancestors.to_vec();
    pending.extend(
        batch
            .into_iter()
            .map(|node| (node, placement, depth, path.clone())),
    );
    Ok(true)
}

/// The scan could not answer, so a caller deciding what the user may see must
/// treat the element as one that presents a surface.
pub(crate) fn incomplete(scan: &'static str) -> AdapterError {
    AdapterError::new(
        ErrorCode::AppUnresponsive,
        "The extras menu bar could not be scanned whole",
    )
    .with_details(serde_json::json!({
        "kind": "status_item_scan",
        "scan": scan,
        "complete": false,
    }))
    .with_disposition(DeliverySemantics::not_delivered())
}

#[cfg(test)]
#[path = "status_item_tests.rs"]
mod tests;
