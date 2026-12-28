use super::frame_match::same_geometry;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::registry::listed_window::ListedWindow;
use crate::system::x11::X11Client;
use crate::system::x11::{control, popups, protocol::WindowKind};
use agent_desktop_core::{AdapterError, Deadline};
use std::collections::{HashMap, HashSet};

const UNPROVEN_KIND: &str = "native_window_unproven";

pub(crate) fn unproven(pid: u32) -> agent_desktop_core::AdapterError {
    agent_desktop_core::AdapterError::new(
        agent_desktop_core::ErrorCode::ActionNotSupported,
        format!(
            "The native window type of accessibility frame owned by pid {pid} could not be proven"
        ),
    )
    .with_details(serde_json::json!({ "kind": UNPROVEN_KIND }))
    .with_disposition(agent_desktop_core::DeliverySemantics::not_delivered())
}

/// Whether the error is the refusal for a frame whose native window could not
/// be proven. A window that changes while the listing reads gives it for that
/// moment, so a caller that waits for a window reads again instead of ending
/// on it.
pub(crate) fn is_unproven(error: &agent_desktop_core::AdapterError) -> bool {
    error
        .details
        .as_ref()
        .and_then(|details| details.get("kind"))
        .and_then(serde_json::Value::as_str)
        == Some(UNPROVEN_KIND)
}

/// Classify a complete, uniform group without choosing a native window identity.
pub(super) fn classify(
    window: &ListedWindow,
    windows: &[ListedWindow],
    clients: &[crate::system::x11::X11Client],
    user_ids: &std::collections::HashSet<u32>,
    helper_ids: &std::collections::HashSet<u32>,
    complete_process: bool,
) -> Result<bool, agent_desktop_core::AdapterError> {
    let frame = &window.frame;
    let frames: Vec<_> = windows
        .iter()
        .filter(|other| !other.unshown)
        .map(|other| &other.frame)
        .collect();
    if !complete_process {
        return Err(unproven(frame.pid));
    }
    let owned: std::collections::HashSet<_> = clients
        .iter()
        .filter(|client| client.pid == Some(frame.pid))
        .map(|client| client.id)
        .collect();
    if owned.is_empty() {
        return Err(unproven(frame.pid));
    }
    if let Some(user) =
        super::embedded_group::classify(window, windows, clients, user_ids, helper_ids)
    {
        return Ok(user);
    }
    if owned.is_subset(user_ids) {
        return (owned.len() == frames.iter().filter(|other| other.pid == frame.pid).count())
            .then_some(true)
            .ok_or_else(|| unproven(frame.pid));
    }
    if owned
        .iter()
        .any(|id| !user_ids.contains(id) && !helper_ids.contains(id))
    {
        return Err(unproven(frame.pid));
    }
    let matching = |frame: &crate::system::x11::FrameFacts| -> std::collections::HashSet<u32> {
        clients
            .iter()
            .filter(|client| client.pid == Some(frame.pid) && same_geometry(frame, client))
            .map(|client| client.id)
            .collect()
    };
    let ids = matching(frame);
    if owned.intersection(user_ids).any(|id| {
        !frames
            .iter()
            .filter(|other| other.pid == frame.pid)
            .any(|other| matching(other).contains(id))
    }) {
        return Err(unproven(frame.pid));
    }
    let user = !ids.is_empty() && ids.is_subset(user_ids);
    if !user && (ids.is_empty() || !ids.is_subset(helper_ids)) {
        return Err(unproven(frame.pid));
    }
    let mut claims = 0;
    for other in frames.iter().filter(|other| other.pid == frame.pid) {
        let other_ids = matching(other);
        if !ids.is_disjoint(&other_ids) {
            if ids != other_ids {
                return Err(unproven(frame.pid));
            }
            claims += 1;
        }
    }
    (claims == ids.len())
        .then_some(user)
        .ok_or_else(|| unproven(frame.pid))
}

/// What the window listing proved about the processes that own the windows.
pub(super) struct Population {
    pub(super) clients: Vec<X11Client>,
    pub(super) users: HashMap<u32, HashSet<u32>>,
    pub(super) helper_ids: HashSet<u32>,
    pub(super) complete: HashSet<u32>,
    pub(super) absent: HashSet<u32>,
    pub(super) windowed: HashSet<u32>,
}

/// Keeps the windows that belong to an application. A frame whose native
/// window type cannot be proven is dropped only when the window manager
/// manages no window of its process and `is_helper` proves that process a
/// helper surface of the session. Any other such frame stays listed on its
/// accessibility evidence alone: a window that cannot be classified must never
/// be hidden, and one process whose native surfaces cannot all be accounted
/// for must not refuse the listing of every other application.
pub(super) fn classified(
    windows: &[ListedWindow],
    population: &Population,
    is_helper: impl Fn(u32) -> bool,
    deadline: agent_desktop_core::Deadline,
) -> Result<Vec<ListedWindow>, agent_desktop_core::AdapterError> {
    let mut listed = Vec::new();
    let mut proven = HashMap::new();
    let no_users = HashSet::new();
    for window in windows {
        deadline.ensure_remaining()?;
        let pid = window.frame.pid;
        if window.unshown {
            listed.push(window.clone());
            continue;
        }
        if population.absent.contains(&pid) {
            continue;
        }
        match classify(
            window,
            windows,
            &population.clients,
            population.users.get(&pid).unwrap_or(&no_users),
            &population.helper_ids,
            population.complete.contains(&pid),
        ) {
            Ok(true) => listed.push(window.clone()),
            Ok(false) => {}
            Err(_) => {
                let helper = !population.windowed.contains(&pid)
                    && *proven.entry(pid).or_insert_with(|| is_helper(pid));
                deadline.ensure_remaining()?;
                if !helper {
                    listed.push(window.clone());
                }
            }
        }
    }
    deadline.ensure_remaining()?;
    Ok(listed)
}

pub(super) fn read_population(
    caps: &SessionCapabilities,
    windows: &[ListedWindow],
    mut clients: Vec<crate::system::x11::X11Client>,
    deadline: Deadline,
) -> Result<Population, AdapterError> {
    let pids: HashSet<_> = windows.iter().map(|window| window.frame.pid).collect();
    let mut user_ids = HashMap::new();
    let mut helper_ids = HashSet::new();
    let mut absent = HashSet::new();
    let mut complete = HashSet::new();
    let mut windowed = HashSet::new();
    for pid in pids {
        deadline.ensure_remaining()?;
        let managed: Vec<_> = clients
            .iter()
            .filter(|client| client.pid == Some(pid))
            .map(|client| client.id)
            .collect();
        if !managed.is_empty() {
            windowed.insert(pid);
        }
        let population = popups::read_native_population(caps, pid, managed.clone(), deadline);
        deadline.ensure_remaining()?;
        if let popups::NativePopulation::Complete { menus } = population {
            if managed.is_empty() && menus.is_empty() {
                absent.insert(pid);
                continue;
            }
            complete.insert(pid);
            helper_ids.extend(menus.iter().map(|menu| menu.id));
            clients.extend(menus);
        }
        let native = control::toplevels_of(caps, pid, deadline);
        deadline.ensure_remaining()?;
        let Some(native) = native.ready() else {
            return Err(unproven(pid));
        };
        let users = user_ids.entry(pid).or_insert_with(HashSet::new);
        for native in native {
            match native.kind {
                WindowKind::Normal | WindowKind::Dialog | WindowKind::Utility => {
                    users.insert(native.id);
                }
                WindowKind::Menu | WindowKind::Dock | WindowKind::Desktop => {
                    helper_ids.insert(native.id);
                }
                WindowKind::Other => {}
            }
        }
    }
    Ok(Population {
        clients,
        users: user_ids,
        helper_ids,
        complete,
        absent,
        windowed,
    })
}

#[cfg(test)]
#[path = "window_filter_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "window_filter_helper_tests.rs"]
mod helper_tests;
