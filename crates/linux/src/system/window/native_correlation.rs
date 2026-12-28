use std::collections::HashMap;

use super::frame_match::match_client;
use crate::system::registry::listed_window::ListedWindow;
use crate::system::x11::{ClientList, FrameFacts, X11Client, X11Evidence, X11Read};

/// What the display server says one listed frame is, over the whole relation
/// of frames to clients rather than frame by frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NativeCorrelation {
    /// The frame and this client are each other's only claimant.
    UniqueBijection(u32),
    /// The frame keeps these candidate clients and nothing tells them apart,
    /// or another frame claims its client.
    Ambiguous(Vec<u32>),
    /// The frame has no candidate client.
    Incomplete,
}

fn drop_unclaimed_husk_claims(frames: &[ListedWindow], found: &mut [Vec<u32>]) {
    let claims: Vec<(u32, Vec<u32>)> = frames
        .iter()
        .zip(found.iter())
        .filter(|(window, _)| !window.unshown)
        .map(|(window, ids)| (window.frame.pid, ids.clone()))
        .collect();
    for (window, ids) in frames.iter().zip(found.iter_mut()) {
        if window.unshown {
            ids.retain(|id| {
                !claims
                    .iter()
                    .any(|(pid, taken)| *pid == window.frame.pid && taken.contains(id))
            });
        }
    }
}

fn break_pair_ties(frames: &[ListedWindow], found: &mut [Vec<u32>], active_client: Option<u32>) {
    let mut groups: HashMap<(u32, &str), Vec<usize>> = HashMap::new();
    for (index, window) in frames.iter().enumerate() {
        if !found[index].is_empty() {
            groups
                .entry((window.frame.pid, window.frame.title.as_str()))
                .or_default()
                .push(index);
        }
    }
    for members in groups.values() {
        let [first, second] = members.as_slice() else {
            continue;
        };
        let ids = found[*first].clone();
        let both_read = [first, second]
            .iter()
            .all(|index| frames[**index].info.state.visible.is_some());
        if ids.len() != 2 || found[*second] != ids || !both_read {
            continue;
        }
        let active = [frames[*first].active, frames[*second].active];
        for (me, index) in [*first, *second].into_iter().enumerate() {
            if let Some(id) = broken_tie(&ids, active_client, (&active, me)) {
                found[index] = vec![id];
            }
        }
    }
}

/// One verdict per frame over the whole relation of frames to clients. A
/// client is the unique bijection of at most one frame, a frame that neither
/// shows nor is iconified never has one, and a frame whose candidates are all
/// claimed by a shown frame of its process claims none of them.
pub(crate) fn classify(frames: &[ListedWindow], clients: &ClientList) -> Vec<NativeCorrelation> {
    let mut found: Vec<Vec<u32>> = frames
        .iter()
        .map(|window| match_client(&window.frame, &clients.clients))
        .collect();
    drop_unclaimed_husk_claims(frames, &mut found);
    break_pair_ties(frames, &mut found, clients.active);
    let mut holders: HashMap<u32, usize> = HashMap::new();
    for id in found.iter().flatten() {
        *holders.entry(*id).or_default() += 1;
    }
    frames
        .iter()
        .zip(found)
        .map(|(window, ids)| match ids.as_slice() {
            [] => NativeCorrelation::Incomplete,
            [only] if !window.unshown && holders.get(only) == Some(&1) => {
                NativeCorrelation::UniqueBijection(*only)
            }
            _ => NativeCorrelation::Ambiguous(ids),
        })
        .collect()
}

/// Removes the husks of closed windows. A toolkit that keeps a top-level
/// window for reuse leaves it on the registry after it hides or closes, with
/// neither `SHOWING` nor `ICONIFIED`. No live window measured lacks both: a
/// minimized one shows or is iconified, and one on another desktop shows.
/// An unshown window stays only when a client of its process that no shown
/// window claims is left to it: a minimized window the window manager still
/// manages is kept, while the husk of a reopened dialog, whose client belongs
/// to the live dialog, is dropped.
pub(crate) fn without_ghosts(
    windows: Vec<ListedWindow>,
    state: &X11Read<ClientList>,
) -> Vec<ListedWindow> {
    if !windows.iter().any(|window| window.unshown) {
        return windows;
    }
    let none = ClientList {
        active: None,
        clients: Vec::new(),
    };
    let list = match state {
        X11Read::Ready(list) => list,
        _ => &none,
    };
    let verdicts = classify(&windows, list);
    windows
        .into_iter()
        .zip(verdicts)
        .filter(|(window, verdict)| !window.unshown || *verdict != NativeCorrelation::Incomplete)
        .map(|(window, _)| window)
        .collect()
}

/// The client of a frame whose process and title match exactly two clients,
/// when every client is accounted for: the one frame of exactly two the
/// toolkit reports active is the client the window manager reports active, and
/// the other frame is the other client. No accessibility field carries the X11
/// window id and a toolkit that reports no global position gives every window
/// the same rectangle, so any other shape stays a tie, three same-titled
/// frames included.
pub(crate) fn broken_tie(
    ids: &[u32],
    active_client: Option<u32>,
    (active, me): (&[bool], usize),
) -> Option<u32> {
    let [first, second] = ids else {
        return None;
    };
    let active_client = active_client.filter(|client| ids.contains(client))?;
    let [left, right] = active else {
        return None;
    };
    if me >= 2 || left == right {
        return None;
    }
    if active[me] {
        return Some(active_client);
    }
    Some(if *first == active_client {
        *second
    } else {
        *first
    })
}

/// What the tied clients agree on, as `read` reads it from each: `None` when
/// they differ or none is listed.
pub(crate) fn tied_agree<T: PartialEq>(
    clients: &[X11Client],
    ids: &[u32],
    read: impl Fn(&X11Client) -> T,
) -> Option<T> {
    let mut values = clients
        .iter()
        .filter(|client| ids.contains(&client.id))
        .map(read);
    let first = values.next()?;
    values.all(|other| other == first).then_some(first)
}

/// What the window manager's answer says about the listed windows.
pub(crate) fn evidence(state: &X11Read<ClientList>, frames: &[FrameFacts]) -> X11Evidence {
    let X11Read::Ready(ClientList { active, clients }) = state else {
        return X11Evidence::Unavailable;
    };
    let Some(active) = active else {
        return X11Evidence::NoActive;
    };
    let mut exact = Vec::new();
    let mut possible = false;
    for (index, frame) in frames.iter().enumerate() {
        match match_client(frame, clients).as_slice() {
            [id] if id == active => exact.push(index),
            ids if ids.contains(active) => possible = true,
            _ => {}
        }
    }
    match (exact.as_slice(), possible) {
        ([only], false) => X11Evidence::Frame(*only),
        ([], false) => X11Evidence::Unmapped,
        _ => X11Evidence::Ambiguous,
    }
}

#[cfg(test)]
#[path = "native_correlation_fixture_tests.rs"]
pub(crate) mod fixture;

#[cfg(test)]
#[path = "native_correlation_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "native_correlation_husk_tests.rs"]
mod husk_tests;

#[cfg(test)]
#[path = "native_correlation_evidence_tests.rs"]
mod evidence_tests;

#[cfg(test)]
#[path = "native_correlation_proof_tests.rs"]
mod proof_tests;
