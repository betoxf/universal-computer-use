use std::time::Duration;

use agent_desktop_core::{
    AdapterError, Deadline, ErrorCode, InteractionLease, InteractionPolicy, NotificationFilter,
    NotificationInfo,
};

use super::session::{Shell, finish_opened, first_read};
use crate::system::SharedBus;
use crate::system::shell::light::Light;
use crate::system::shell::search::Walk;
use crate::tree::AtspiElement;
use crate::tree::vocabulary::role_numbers::{LABEL, NOTIFICATION, PUSH_BUTTON};

const UNREADABLE_ENTRY: &str = "A notification in the message list has no readable title";
const PARTIAL_READ: &str = "The message list could only be read in part";
const LABEL_RETRIES: usize = 12;
const LABEL_RETRY_GAP: Duration = Duration::from_millis(100);

#[derive(Debug, Clone)]
pub(crate) struct Entry {
    pub(crate) info: NotificationInfo,
    pub(crate) node: AtspiElement,
    pub(crate) header: Vec<Light>,
    pub(crate) actions: Vec<Light>,
}

impl Entry {
    /// The header buttons in the order a dismissal tries them, the last
    /// first. Which of them closes the entry is told by its effect.
    pub(crate) fn close_candidates(&self) -> impl Iterator<Item = &Light> {
        self.header.iter().rev()
    }

    /// The header button before the last one, which reveals the actions.
    pub(crate) fn expand(&self) -> Option<&Light> {
        self.header
            .len()
            .checked_sub(2)
            .and_then(|at| self.header.get(at))
    }
}

pub(crate) fn list(
    bus: &SharedBus,
    filter: &NotificationFilter,
    policy: InteractionPolicy,
    deadline: Deadline,
    lease: Option<&InteractionLease>,
) -> Result<Vec<NotificationInfo>, AdapterError> {
    list_in(&Shell::live(bus), filter, policy, deadline, lease)
}

/// Lists the message list, opening a closed list for the read and closing it
/// again when the request is headed; see [`first_read`].
pub(crate) fn list_in(
    shell: &Shell<'_>,
    filter: &NotificationFilter,
    policy: InteractionPolicy,
    deadline: Deadline,
    lease: Option<&InteractionLease>,
) -> Result<Vec<NotificationInfo>, AdapterError> {
    let (entries, opened) = first_read(shell, policy, lease, deadline, |within| {
        read_listing(shell, within)
    })?;
    let entries = finish_opened(opened, Ok(entries))?;
    Ok(apply_filter(
        entries.into_iter().map(|entry| entry.info).collect(),
        filter,
    ))
}

/// Reads the message list through its container only, so banner copies never
/// contribute. A container the footer row proves is an empty list when it
/// holds no entry; a cut-short read is an error, so empty and unreadable stay
/// apart. A daemon that exposes no shell tree fails closed here.
pub(crate) fn read_listing(
    shell: &Shell<'_>,
    deadline: Deadline,
) -> Result<Vec<Entry>, AdapterError> {
    (shell.daemon)(deadline)?;
    let mut tries = 0;
    loop {
        match read_listing_once(shell, deadline) {
            Err(error)
                if matches!(error.message.as_str(), UNREADABLE_ENTRY | PARTIAL_READ)
                    && tries < LABEL_RETRIES =>
            {
                tries += 1;
                if deadline.is_expired() {
                    return Err(error);
                }
                std::thread::sleep(LABEL_RETRY_GAP);
            }
            other => return other,
        }
    }
}

fn read_listing_once(shell: &Shell<'_>, deadline: Deadline) -> Result<Vec<Entry>, AdapterError> {
    let walked = (shell.read)(deadline)?;
    if !walked.complete {
        return Err(if deadline.is_expired() {
            deadline.timeout_error()
        } else {
            AdapterError::new(ErrorCode::Internal, PARTIAL_READ)
                .with_suggestion("Retry the command; the shell tree changed while it was read")
        });
    }
    roots(&walked)
        .into_iter()
        .enumerate()
        .map(|(position, root)| {
            extract(&walked, root, position + 1).ok_or_else(|| {
                AdapterError::new(ErrorCode::Internal, UNREADABLE_ENTRY)
                    .with_suggestion("Retry the command; report the platform detail if it persists")
            })
        })
        .collect()
}

/// Filters keep the indices the unfiltered read assigned, then apply the
/// limit, so a filtered entry is still addressed by its place in the list.
pub(crate) fn apply_filter(
    entries: Vec<NotificationInfo>,
    filter: &NotificationFilter,
) -> Vec<NotificationInfo> {
    entries
        .into_iter()
        .filter(|info| matches_filters(info, filter))
        .take(filter.limit.unwrap_or(usize::MAX))
        .collect()
}

pub(crate) fn matches_app(info: &NotificationInfo, app: &str) -> bool {
    info.app_name.to_lowercase().contains(&app.to_lowercase())
}

fn matches_filters(info: &NotificationInfo, filter: &NotificationFilter) -> bool {
    let words = |text: &str| {
        let body = info.body.as_deref().unwrap_or("");
        format!("{} {body} {}", info.title, info.app_name)
            .to_lowercase()
            .contains(&text.to_lowercase())
    };
    filter
        .app
        .as_deref()
        .is_none_or(|app| matches_app(info, app))
        && filter.text.as_deref().is_none_or(words)
}

/// The notification nodes of a reading that stand under no other one.
pub(crate) fn roots(walk: &Walk) -> Vec<usize> {
    let mut roots: Vec<usize> = Vec::new();
    for (at, visit) in walk.visits.iter().enumerate() {
        let nested = roots.iter().any(|root| walk.within(at, *root));
        if visit.light.role == NOTIFICATION && !nested {
            roots.push(at);
        }
    }
    roots
}

/// Reads one entry from the nodes under its notification node.
///
/// The shell lays an entry out as a header, the body and the action row. The
/// header is the one container that holds the unnamed push buttons, so it is
/// found by the controls it carries and not by any text: its first label is
/// the app and later labels are the age. Labels outside the header are the
/// title, then the body. Named push buttons outside the header are the
/// actions.
pub(crate) fn extract(walk: &Walk, root: usize, index: usize) -> Option<Entry> {
    let below: Vec<usize> = (root + 1..walk.visits.len())
        .take_while(|at| walk.within(*at, root))
        .collect();
    let light = |at: usize| &walk.visits[at].light;
    let is_button = |at: &usize| light(*at).role == PUSH_BUTTON;
    let buttons: Vec<usize> = below
        .iter()
        .copied()
        .filter(is_button)
        .filter(|at| {
            let nested = below
                .iter()
                .filter(|outer| is_button(outer) && *outer != at)
                .any(|outer| walk.within(*at, *outer));
            !nested
        })
        .collect();
    let unnamed = |at: &usize| light(*at).name.trim().is_empty();
    let header = buttons
        .iter()
        .find(|at| unnamed(at))
        .and_then(|at| walk.visits[*at].parent)?;
    let (mut heading, mut content) = (Vec::new(), Vec::new());
    for at in &below {
        let label = light(*at);
        let pressable = buttons.iter().any(|button| walk.within(*at, *button));
        if label.role != LABEL || label.name.trim().is_empty() || pressable {
            continue;
        }
        if walk.within(*at, header) {
            heading.push(label.name.as_str());
        } else {
            content.push(label.name.as_str());
        }
    }
    let (mut controls, mut actions) = (Vec::new(), Vec::new());
    for at in &buttons {
        match (walk.within(*at, header), unnamed(at)) {
            (true, true) => controls.push(light(*at).clone()),
            (false, false) => actions.push(light(*at).clone()),
            _ => {}
        }
    }
    let (app_name, title) = (heading.first()?, content.first()?);
    let body: Vec<&str> = content.iter().skip(1).copied().collect();
    Some(Entry {
        info: NotificationInfo {
            index,
            app_name: (*app_name).to_owned(),
            title: (*title).to_owned(),
            body: (!body.is_empty()).then(|| body.join("\n")),
            actions: actions.iter().map(|action| action.name.clone()).collect(),
        },
        node: light(root).element.clone(),
        header: controls,
        actions,
    })
}

#[cfg(test)]
#[path = "list_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "list_closed_tests.rs"]
mod closed_tests;
