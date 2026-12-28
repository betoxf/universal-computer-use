use super::native_correlation::NativeCorrelation;
use super::surface_state::{Active, Mapping, Stacking};
use crate::system::registry::listed_window::ListedWindow;
use crate::system::x11::protocol::Desktops;
use crate::system::x11::{ClientList, X11Read};

pub(super) fn clients_of(correlation: &NativeCorrelation) -> &[u32] {
    match correlation {
        NativeCorrelation::UniqueBijection(id) => std::slice::from_ref(id),
        NativeCorrelation::Ambiguous(ids) => ids,
        NativeCorrelation::Incomplete => &[],
    }
}

pub(super) fn agreed<T: PartialEq>(ids: &[u32], read: impl Fn(u32) -> T) -> Option<T> {
    let mut values = ids.iter().map(|id| read(*id));
    let first = values.next()?;
    values.all(|other| other == first).then_some(first)
}

pub(super) fn display_hidden(ids: &[u32], state: &X11Read<ClientList>) -> Option<bool> {
    let X11Read::Ready(list) = state else {
        return None;
    };
    agreed(ids, |id| {
        list.clients
            .iter()
            .find(|client| client.id == id)
            .map(|client| client.hidden)
    })
    .flatten()
}

/// Where the frame is shown, from the display server first. GTK 4 and Qt
/// report `SHOWING` for a window that is minimized or on another desktop, so
/// only `ICONIFIED` is a positive.
pub(crate) fn mapping_of(
    window: &ListedWindow,
    correlation: &NativeCorrelation,
    state: &X11Read<ClientList>,
    desktops: Option<&Desktops>,
) -> Mapping {
    let ids = clients_of(correlation);
    let hidden = display_hidden(ids, state);
    let elsewhere = desktops.and_then(|desktops| agreed(ids, |id| desktops.hides(id)));
    if hidden == Some(true) {
        return Mapping::Minimized;
    }
    if elsewhere == Some(true) {
        return Mapping::OtherDesktop;
    }
    if window.info.state.minimized == Some(true) {
        return Mapping::Minimized;
    }
    if window.unshown {
        return Mapping::Unshown;
    }
    match (window.info.state.visible, hidden, elsewhere) {
        (Some(true), Some(false), Some(false)) => Mapping::Shown,
        _ => Mapping::Unknown,
    }
}

/// Whether the frame is the one the window manager reports active.
pub(crate) fn active_of(
    window: &ListedWindow,
    correlation: &NativeCorrelation,
    state: &X11Read<ClientList>,
) -> Active {
    let (X11Read::Ready(list), NativeCorrelation::UniqueBijection(client)) = (state, correlation)
    else {
        return Active::Unknown;
    };
    match list.active {
        Some(active) if active == *client => {
            if window.active {
                Active::Yes
            } else {
                Active::Unknown
            }
        }
        _ => Active::No,
    }
}

/// How far above the bottom of the stacking order the frame's client sits.
pub(crate) fn stacking_of(correlation: &NativeCorrelation, stack: &[u32]) -> Stacking {
    let NativeCorrelation::UniqueBijection(client) = correlation else {
        return Stacking::Unknown;
    };
    stack
        .iter()
        .rposition(|entry| entry == client)
        .map_or(Stacking::Unknown, Stacking::Height)
}
