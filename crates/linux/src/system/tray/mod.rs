use agent_desktop_core::{AdapterError, Deadline, HitTestResult, Point, RefEntry};

mod call;
mod execute;
mod item;
mod live;
mod menu_event;
mod menu_layout;
mod node_evidence;
pub(crate) mod view;
mod watcher;

#[cfg(test)]
mod fit_tests;

pub(crate) use execute::execute;
pub(crate) use execute::resolve;
pub(crate) use live::{element as live_element, observe};
pub(crate) use watcher::require as require_watcher;

/// A tray item or one of its menu entries, named by D-Bus identity.
#[derive(Debug, Clone, PartialEq, Eq, zbus::export::serde::Deserialize)]
#[serde(crate = "zbus::export::serde", deny_unknown_fields)]
pub(crate) struct TrayTarget {
    pub(crate) owner: String,
    pub(crate) object_path: String,
    pub(crate) menu_path: Option<String>,
    pub(crate) entry_id: Option<i32>,
    pub(crate) label_path: Vec<String>,
}

/// Whether a stored ref names a tray item or one of its menu entries.
pub(crate) fn owns(entry: &RefEntry) -> bool {
    entry
        .identity
        .native_id
        .as_ref()
        .is_some_and(|id| execute::is_tray_id(&id.value))
}

pub(crate) fn hit_test(
    target: &TrayTarget,
    _point: Point,
    deadline: Deadline,
) -> Result<HitTestResult, AdapterError> {
    live::element(target, deadline)?;
    Ok(HitTestResult::Unknown)
}
