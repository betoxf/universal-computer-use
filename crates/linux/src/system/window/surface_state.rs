use std::sync::Arc;

use agent_desktop_core::ProcessIdentity;

use super::native_correlation::{NativeCorrelation, classify};
use super::surface_mapping::{active_of, agreed, clients_of, mapping_of, stacking_of};
use crate::system::registry::listed_window::ListedWindow;
use crate::system::x11::protocol::Desktops;
use crate::system::x11::{ClientList, X11Client, X11Read};
use crate::tree::placement::transform::{
    MeasureInput, Space, Transform, Uncalibrated, measure, visible_of,
};
use crate::tree::vocabulary::states::{ACTIVE, ICONIFIED, MODAL, SHOWING, StateBits};
use crate::tree::{Extents, Field};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Owner {
    Same(ProcessIdentity),
    Replaced,
    Gone,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SurfaceTransport {
    X11Native,
    XWayland,
    WaylandNative,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mapping {
    Shown,
    Minimized,
    OtherDesktop,
    Unshown,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Active {
    Yes,
    No,
    Unknown,
}

pub(crate) type Shadow = (i32, i32, i32, i32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Placement {
    Known {
        visible: Extents,
        shadow: Shadow,
        transform: Transform,
    },
    Unknown(Uncalibrated),
}

impl Placement {
    /// Returns the client-side shadow and calibrated scale when known.
    pub(crate) fn shadow_and_scale(
        self,
    ) -> (Shadow, Option<crate::tree::placement::transform::Quarter>) {
        match self {
            Self::Known {
                shadow,
                transform: Transform::Calibrated(c),
                ..
            } => (shadow, Some(c.scale())),
            Self::Known { shadow, .. } => (shadow, None),
            Self::Unknown(_) => ((0, 0, 0, 0), None),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stacking {
    Height(usize),
    Unknown,
}

/// What the displays say about one listed frame, built fresh for each use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SurfaceState {
    pub(crate) owner: Owner,
    pub(crate) correlation: X11Read<NativeCorrelation>,
    pub(crate) transport: SurfaceTransport,
    pub(crate) mapping: Mapping,
    pub(crate) active: Active,
    pub(crate) placement: Placement,
    pub(crate) stacking: Stacking,
    /// The display server's client list this record was read with, shared by
    /// every record of one read.
    pub(crate) clients: Arc<[X11Client]>,
}

impl SurfaceState {
    pub(crate) fn gone() -> Self {
        Self {
            owner: Owner::Gone,
            ..Self::unread(X11Read::Unavailable)
        }
    }

    pub(crate) fn unread(correlation: X11Read<NativeCorrelation>) -> Self {
        Self {
            owner: Owner::Unknown,
            correlation,
            transport: SurfaceTransport::Unknown,
            mapping: Mapping::Unknown,
            active: Active::Unknown,
            placement: Placement::Unknown(Uncalibrated::NoNativeEvidence),
            stacking: Stacking::Unknown,
            clients: Arc::from([]),
        }
    }

    /// The one client the frame and the display server agree on.
    pub(crate) fn unique_client(&self) -> Option<u32> {
        match self.correlation {
            X11Read::Ready(NativeCorrelation::UniqueBijection(client)) => Some(client),
            _ => None,
        }
    }

    /// The transform that maps this frame's toolkit coordinates to X pixels,
    /// or why none was measured.
    pub(crate) fn transform(&self) -> Transform {
        match self.placement {
            Placement::Known { transform, .. } => transform,
            Placement::Unknown(reason) => Transform::Uncalibrated(reason),
        }
    }

    /// The transform a pointer is aimed through: only an X11 or XWayland
    /// surface has one, because a native Wayland surface is refused before
    /// any spatial read.
    pub(crate) fn pointer_transform(&self) -> Option<Transform> {
        matches!(
            self.transport,
            SurfaceTransport::X11Native | SurfaceTransport::XWayland
        )
        .then(|| self.transform())
    }

    #[cfg(test)]
    pub(crate) fn for_test(correlation: NativeCorrelation) -> Self {
        Self::unread(X11Read::Ready(correlation))
    }
}

/// What a frame's state set says. `None` is a state read that failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FrameState {
    pub(crate) visible: Option<bool>,
    pub(crate) minimized: Option<bool>,
    pub(crate) active: Option<bool>,
    pub(crate) modal: Option<bool>,
}

pub(crate) fn frame_state(states: &Field<Vec<u32>>) -> FrameState {
    let bits = states.present().map(|words| StateBits::new(words));
    FrameState {
        visible: bits.map(|bits| bits.has(SHOWING)),
        minimized: bits.map(|bits| bits.has(ICONIFIED)),
        active: bits.map(|bits| bits.has(ACTIVE)),
        modal: bits.map(|bits| bits.has(MODAL)),
    }
}

/// The kind of X control endpoint the session offers, as far as it was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Endpoint {
    X11Native,
    XWayland,
    WaylandOnly,
    Unknown,
}

/// What the display servers said about the listed frames.
pub(crate) struct SurfaceEvidence<'a> {
    pub(crate) native: &'a X11Read<ClientList>,
    pub(crate) desktops: Option<&'a Desktops>,
    pub(crate) stack: Option<&'a [u32]>,
    pub(crate) endpoint: Endpoint,
    pub(crate) generation: u64,
}

fn transport_of(
    endpoint: Endpoint,
    window: &ListedWindow,
    correlation: &NativeCorrelation,
    native: &X11Read<ClientList>,
) -> SurfaceTransport {
    match endpoint {
        Endpoint::X11Native => SurfaceTransport::X11Native,
        Endpoint::WaylandOnly => SurfaceTransport::WaylandNative,
        Endpoint::Unknown => SurfaceTransport::Unknown,
        Endpoint::XWayland => match (correlation, native) {
            (NativeCorrelation::UniqueBijection(_), _) => SurfaceTransport::XWayland,
            (_, X11Read::Ready(list))
                if list
                    .clients
                    .iter()
                    .all(|client| client.pid.is_some_and(|pid| pid != window.frame.pid)) =>
            {
                SurfaceTransport::WaylandNative
            }
            _ => SurfaceTransport::Unknown,
        },
    }
}

fn agreed_shadow(clients: &[X11Client], ids: &[u32]) -> Option<Shadow> {
    agreed(ids, |id| {
        clients
            .iter()
            .find(|client| client.id == id)
            .map(|client| client.shadow)
    })
    .flatten()
}

/// The rectangle `list-windows` reports and the transform that maps the
/// toolkit's coordinates to X pixels. The rectangle is the one client's drawn
/// area in X pixels, less its client-side shadow and never its window
/// manager decoration: the one meaning that `move-window`, `resize-window`
/// and placement all share. A toolkit without global positions has no
/// rectangle without one unique client; a global toolkit with none falls back
/// to the toolkit's own extents, less the shadow every tied client agrees on.
/// The transform is measured here and nowhere else.
fn placement_of(
    window: &ListedWindow,
    correlation: &X11Read<NativeCorrelation>,
    clients: &[X11Client],
    evidence: (u64, SurfaceTransport),
) -> Placement {
    let ids = match correlation {
        X11Read::Ready(verdict) => clients_of(verdict),
        _ => &[],
    };
    let transform = measure(MeasureInput {
        generation: evidence.0,
        transport: evidence.1,
        correlation,
        clients,
        frame: window.frame.extents,
        space: Space::of(window.frame.global_position),
    });
    let client = match ids {
        [id] => clients.iter().find(|client| client.id == *id),
        _ => None,
    };
    let unmeasured = match transform {
        Transform::Uncalibrated(reason) => reason,
        Transform::Calibrated(_) => Uncalibrated::NoNativeEvidence,
    };
    let drawn_by_client = client.and_then(|client| {
        Some(Placement::Known {
            visible: visible_of(client)?,
            shadow: client.shadow,
            transform,
        })
    });
    if let Some(placement) = drawn_by_client {
        return placement;
    }
    if !window.frame.global_position {
        return Placement::Unknown(unmeasured);
    }
    let Some(extents) = window.frame.extents else {
        return Placement::Unknown(unmeasured);
    };
    let shadow = agreed_shadow(clients, ids);
    let (left, top, right, bottom) = shadow.unwrap_or((0, 0, 0, 0));
    Placement::Known {
        visible: Extents {
            x: extents.x + left,
            y: extents.y + top,
            width: extents.width - left - right,
            height: extents.height - top - bottom,
        },
        shadow: shadow.unwrap_or((0, 0, 0, 0)),
        transform,
    }
}

/// One record per listed frame, from one reading of the displays.
pub(crate) fn surface_states(
    windows: &[ListedWindow],
    evidence: &SurfaceEvidence<'_>,
) -> Vec<SurfaceState> {
    let verdicts: Vec<X11Read<NativeCorrelation>> = match evidence.native {
        X11Read::Ready(list) => classify(windows, list)
            .into_iter()
            .map(X11Read::Ready)
            .collect(),
        X11Read::NotX11 => vec![X11Read::NotX11; windows.len()],
        X11Read::NoManager => vec![X11Read::NoManager; windows.len()],
        X11Read::Unavailable => vec![X11Read::Unavailable; windows.len()],
    };
    let clients: &[X11Client] = match evidence.native {
        X11Read::Ready(list) => &list.clients,
        _ => &[],
    };
    let shared: Arc<[X11Client]> = Arc::from(clients);
    windows
        .iter()
        .zip(verdicts)
        .map(|(window, correlation)| {
            let verdict = match &correlation {
                X11Read::Ready(verdict) => verdict.clone(),
                _ => NativeCorrelation::Incomplete,
            };
            let transport = transport_of(evidence.endpoint, window, &verdict, evidence.native);
            SurfaceState {
                owner: window
                    .info
                    .process_instance
                    .as_deref()
                    .map_or(Owner::Unknown, |instance| {
                        Owner::Same(ProcessIdentity::new(window.info.pid, instance))
                    }),
                transport,
                mapping: mapping_of(window, &verdict, evidence.native, evidence.desktops),
                active: active_of(window, &verdict, evidence.native),
                placement: placement_of(
                    window,
                    &correlation,
                    clients,
                    (evidence.generation, transport),
                ),
                stacking: evidence
                    .stack
                    .map_or(Stacking::Unknown, |stack| stacking_of(&verdict, stack)),
                correlation,
                clients: Arc::clone(&shared),
            }
        })
        .collect()
}

#[cfg(test)]
#[path = "surface_state_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "surface_state_place_tests.rs"]
mod place_tests;

#[cfg(test)]
#[path = "surface_state_shadow_tests.rs"]
mod shadow_tests;
