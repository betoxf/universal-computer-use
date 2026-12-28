use super::X11Client;
use super::protocol::PopupWindow;
use crate::tree::Extents;

/// The window a popup is read for: the managed client that owns it, when the
/// owner frame has exactly one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PopupOwner {
    Client { id: u32, sole_window: bool },
    Unknown,
}

/// The one popup window that `owner` owns among `matching`, the popups of its
/// process that have the wanted geometry. With a `WM_TRANSIENT_FOR` edge, the
/// popup is attributed only when the edge names the owner's client. With no
/// edge, it is attributed only when the owner's process has one managed window,
/// so size never crosses windows; an unknown owner is attributed only when the
/// process has one popup. Two or more matches are never attributed.
pub(crate) fn owned_popup(
    matching: &[PopupWindow],
    all: usize,
    owner: PopupOwner,
) -> Option<PopupWindow> {
    let [only] = matching else {
        return None;
    };
    match (owner, only.transient_for) {
        (PopupOwner::Client { id, .. }, Some(edge)) => (edge == id).then_some(*only),
        (
            PopupOwner::Client {
                sole_window: true, ..
            },
            None,
        ) => Some(*only),
        (
            PopupOwner::Client {
                sole_window: false, ..
            },
            None,
        ) => None,
        (PopupOwner::Unknown, None) => (all == 1).then_some(*only),
        (PopupOwner::Unknown, Some(_)) => None,
    }
}

pub(crate) fn owner_of(client: u32, clients: &[X11Client], pid: u32) -> PopupOwner {
    let sole_window = clients
        .iter()
        .filter(|listed| listed.pid == Some(pid))
        .count()
        == 1;
    PopupOwner::Client {
        id: client,
        sole_window,
    }
}

pub(super) fn owned_among(
    popups: &[PopupWindow],
    owner: PopupOwner,
    wanted: impl Fn(&PopupWindow) -> bool,
) -> Option<PopupWindow> {
    let matching: Vec<PopupWindow> = popups
        .iter()
        .copied()
        .filter(|popup| wanted(popup))
        .collect();
    owned_popup(&matching, popups.len(), owner)
}

pub(super) fn matching_popup(
    popups: &[PopupWindow],
    (screen, window): (Extents, Extents),
    owner: PopupOwner,
) -> Option<PopupWindow> {
    owned_among(popups, owner, |popup| {
        crate::tree::placement::calibrate::origins_agree(
            screen,
            window,
            (popup.bounds.x, popup.bounds.y),
        ) && crate::tree::placement::extents::aimable(screen)
            && crate::tree::placement::extents::aimable(window)
            && (screen.width, screen.height) == (window.width, window.height)
            && window.x >= 0
            && window.y >= 0
            && i64::from(window.x) + i64::from(window.width) <= i64::from(popup.bounds.width)
            && i64::from(window.y) + i64::from(window.height) <= i64::from(popup.bounds.height)
    })
}

/// Whether the popup `owner` owns is drawn at a device scale other than the
/// toolkit's logical one: no popup of `size` exists, but the one popup the
/// owner owns fits `size` at another quarter step. Without an ownership edge
/// the popup is the owner's only when it is the process's one popup. Its place on the display
/// cannot be told from the logical size, so a pointer is not aimed at it.
pub(crate) fn scaled_popup(popups: &[PopupWindow], size: (i32, i32), owner: PopupOwner) -> bool {
    let logical = crate::tree::Extents {
        x: 0,
        y: 0,
        width: size.0,
        height: size.1,
    };
    let mut owned = popups
        .iter()
        .filter(|popup| match (owner, popup.transient_for) {
            (PopupOwner::Client { id, .. }, Some(edge)) => edge == id,
            _ => popups.len() == 1,
        });
    let (Some(only), None) = (owned.next(), owned.next()) else {
        return false;
    };
    crate::tree::placement::transform::fitted_scale(only.bounds, logical)
        .is_some_and(|scale| scale != crate::tree::placement::transform::Quarter::UNIT)
}

#[cfg(test)]
#[path = "popup_owner_tests.rs"]
mod tests;
