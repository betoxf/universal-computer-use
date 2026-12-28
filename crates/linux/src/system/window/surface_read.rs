use std::cell::OnceCell;
use std::collections::HashSet;
use std::sync::Arc;

use agent_desktop_core::{AdapterError, Deadline, ProcessIdentity};

use super::native_correlation::{NativeCorrelation, without_ghosts};
use super::surface_state::{Endpoint, Owner, SurfaceEvidence, SurfaceState, surface_states};
use super::window_filter::{classified, read_population, unproven};
use super::window_listing::{IDS_DIR, of_stopped_apps, project, read_frames};
use super::window_ops::require_complete_frames;
use crate::system::SharedBus;
use crate::system::app::app_names::{RuntimeTextStore, instance_stem};
use crate::system::bus::window_id;
use crate::system::display::display_error::display_cause_error;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::process::protected::{DisplayOwner, is_helper_surface};
use crate::system::process::{liveness, proc_stat};
use crate::system::registry::listed_window::ListedWindow;
use crate::system::registry::registry_app::RegistryApp;
use crate::system::registry::registry_frames::{AppOutcome, RootRead};
use crate::system::registry::{Registry, read_registry_for};
use crate::system::signal::signal_inventory::{chosen_apps, gather};
use crate::system::x11::protocol::read_desktops;
use crate::system::x11::stacking::start_client_stack;
use crate::system::x11::{self, ClientList, DisplayReader, X11Read, control};
use crate::tree::AtspiElement;

/// The listed frames of the selected applications with one record each, how
/// each application's read went, and the one client list every record was
/// judged against.
pub(crate) struct SurfaceRead {
    pub(crate) windows: Vec<ListedWindow>,
    pub(crate) states: Vec<SurfaceState>,
    pub(crate) outcomes: Vec<AppOutcome>,
    pub(crate) native: X11Read<ClientList>,
    pub(crate) recovered: Vec<usize>,
}

/// How the session's X control endpoint reads, and whether native windows are
/// classified by the X11 display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Reach {
    pub(super) endpoint: Endpoint,
    pub(super) reads_x11: bool,
}

/// Whether the window listing classifies frames by the native windows of an
/// X11 display. A display that is an Xwayland shows only the X clients of a
/// Wayland desktop, so the frames of its native Wayland applications and of
/// the compositor have no native window to prove; they are classified as on a
/// Wayland session. The probe runs only for an X11 display, and one that does
/// not answer is not a proof, so the display is then read as plain X11 with an
/// unknown endpoint.
pub(super) fn read_reach(
    caps: &SessionCapabilities,
    probe: impl FnOnce() -> Option<bool>,
) -> Result<Reach, AdapterError> {
    match caps.desktop() {
        DesktopTransport::Wayland(_) => Ok(Reach {
            endpoint: if caps.xwayland().is_some() {
                Endpoint::XWayland
            } else {
                Endpoint::WaylandOnly
            },
            reads_x11: false,
        }),
        DesktopTransport::X11Native(_) => Ok(match probe() {
            Some(false) => Reach {
                endpoint: Endpoint::X11Native,
                reads_x11: true,
            },
            Some(true) => Reach {
                endpoint: Endpoint::XWayland,
                reads_x11: false,
            },
            None => Reach {
                endpoint: Endpoint::Unknown,
                reads_x11: true,
            },
        }),
        DesktopTransport::BusOnly(cause) => Err(display_cause_error(cause)
            .with_disposition(agent_desktop_core::DeliverySemantics::not_delivered())),
    }
}

/// Drops the frames of the process that owns the display socket. On Wayland
/// that is the compositor, whose frames are the shell's own surfaces; every
/// other application keeps its accessibility classification. An owner that
/// cannot be proven drops nothing, so no window is hidden without proof.
pub(super) fn without_owner_frames(
    windows: Vec<ListedWindow>,
    is_owner: impl Fn(u32) -> bool,
    deadline: Deadline,
) -> Result<Vec<ListedWindow>, AdapterError> {
    let pids: HashSet<u32> = windows.iter().map(|window| window.frame.pid).collect();
    let mut owners = HashSet::new();
    for pid in pids {
        deadline.ensure_remaining()?;
        if is_owner(pid) {
            owners.insert(pid);
        }
    }
    deadline.ensure_remaining()?;
    Ok(windows
        .into_iter()
        .filter(|window| !owners.contains(&window.frame.pid))
        .collect())
}

/// Keeps the windows that belong to an application, judged against the one
/// client list read for the pass.
pub(super) fn without_helpers(
    windows: Vec<ListedWindow>,
    caps: &SessionCapabilities,
    native: &X11Read<ClientList>,
    deadline: Deadline,
) -> Result<(Vec<ListedWindow>, Endpoint), AdapterError> {
    deadline.ensure_remaining()?;
    if windows.iter().all(|window| window.unshown) {
        return Ok((windows, Endpoint::Unknown));
    }
    let reach = read_reach(caps, || control::xwayland_probe(caps, deadline))?;
    if !reach.reads_x11 {
        let owner = DisplayOwner::read(caps, deadline);
        let kept = without_owner_frames(
            windows,
            |pid| owner.is_owner(pid).unwrap_or(false),
            deadline,
        )?;
        return Ok((kept, reach.endpoint));
    }
    deadline.ensure_remaining()?;
    let X11Read::Ready(list) = native else {
        return Err(unproven(windows[0].frame.pid));
    };
    let population = read_population(caps, &windows, list.clients.clone(), deadline)?;
    let owner = OnceCell::new();
    let kept = classified(
        &windows,
        &population,
        |pid| {
            let owner = owner.get_or_init(|| DisplayOwner::read(caps, deadline));
            is_helper_surface(pid, owner).unwrap_or(false)
        },
        deadline,
    )?;
    Ok((kept, reach.endpoint))
}

fn remember_ids(windows: &[ListedWindow], states: &[SurfaceState], ids: Option<&RuntimeTextStore>) {
    let Some(ids) = ids else {
        return;
    };
    for (window, state) in windows.iter().zip(states) {
        let (X11Read::Ready(NativeCorrelation::UniqueBijection(client)), Some(instance)) =
            (&state.correlation, window.info.process_instance.as_deref())
        else {
            continue;
        };
        ids.remember(&instance_stem(*client, instance), &window.info.id);
    }
}

/// The frames of the applications `select` accepts and the state of each
/// frame, from one frame read, one client list, one stacking order and one
/// desktop table. `full` also reads the layout and recovers the windows of
/// stopped applications from the display server.
fn read_with(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    registry: &Registry,
    select: &dyn Fn(&RegistryApp) -> bool,
    full: bool,
    deadline: Deadline,
) -> Result<SurfaceRead, AdapterError> {
    let pending = DisplayReader::new(caps).start_control_read();
    let desktops = full.then(|| {
        let caps = caps.clone();
        x11::start(move || read_desktops(&caps))
    });
    let stack = full.then(|| start_client_stack(caps)).flatten();
    let chosen = chosen_apps(registry, select, proc_stat::is_stopped);
    let (windows, outcomes) = gather(&chosen, |roots| read_frames(bus, roots, deadline))?;
    let native = pending.finish(deadline).unwrap_or(X11Read::Unavailable);
    let (windows, endpoint) = without_helpers(windows, caps, &native, deadline)?;
    let mut windows = without_ghosts(windows, &native);
    let kept = windows.len();
    let mut recovered = Vec::new();
    if full {
        let ids = RuntimeTextStore::in_runtime_dir(IDS_DIR);
        let stopped = of_stopped_apps(
            registry,
            select,
            |pid, instance| liveness::liveness(pid, instance) == liveness::Liveness::Stopped,
            &native,
            |client, instance| ids.as_ref()?.recall(&instance_stem(client, instance)),
        );
        recovered = stopped.iter().map(|window| window.app).collect();
        recovered.sort_unstable();
        recovered.dedup();
        windows.extend(stopped);
        let desktops = desktops.and_then(|read| read.finish(deadline)).flatten();
        let stack = stack.and_then(|read| read.finish(deadline)).flatten();
        let states = surface_states(
            &windows,
            &SurfaceEvidence {
                native: &native,
                desktops: desktops.as_ref(),
                stack: stack.as_deref(),
                endpoint,
                generation: caps.generation(),
            },
        );
        remember_ids(&windows[..kept], &states[..kept], ids.as_ref());
        return Ok(SurfaceRead {
            windows,
            states,
            outcomes,
            native,
            recovered,
        });
    }
    let states = surface_states(
        &windows,
        &SurfaceEvidence {
            native: &native,
            desktops: None,
            stack: None,
            endpoint,
            generation: caps.generation(),
        },
    );
    Ok(SurfaceRead {
        windows,
        states,
        outcomes,
        native,
        recovered,
    })
}

/// The listing read: frames, stopped applications' windows, layout.
pub(crate) fn read_surfaces(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    registry: &Registry,
    select: impl Fn(&RegistryApp) -> bool,
    deadline: Deadline,
) -> Result<SurfaceRead, AdapterError> {
    read_with(bus, caps, registry, &select, true, deadline)
}

/// The frames and per-application outcomes of the applications `select`
/// accepts, with no stopped applications' windows and no layout read.
pub(crate) fn read_frames_of(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    registry: &Registry,
    select: impl Fn(&RegistryApp) -> bool,
    deadline: Deadline,
) -> Result<SurfaceRead, AdapterError> {
    read_with(bus, caps, registry, &select, false, deadline)
}

/// Who owns the frame now, against the identity its caller stored.
pub(crate) fn owner_of(found: Option<&ProcessIdentity>, stored: Option<&ProcessIdentity>) -> Owner {
    match (found, stored) {
        (Some(found), Some(stored)) if found == stored => Owner::Same(found.clone()),
        (Some(_), Some(_)) => Owner::Replaced,
        (None, Some(_)) => Owner::Gone,
        (Some(found), None) => Owner::Same(found.clone()),
        (None, None) => Owner::Unknown,
    }
}

/// The listed window of one frame, placed as the listing places it, and its
/// state, read through the same pipeline as the listing for the owner process
/// only. `None` when the frame is no longer listed.
pub(crate) fn read_surface(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    frame: &AtspiElement,
    owner: Option<&ProcessIdentity>,
    deadline: Deadline,
) -> Result<Option<(ListedWindow, SurfaceState)>, AdapterError> {
    let pid = frame.pid();
    let registry = read_registry_for(bus, Some(pid), deadline)?;
    let select = |app: &RegistryApp| app.root.pid() == pid;
    let mut read = read_frames_of(bus, caps, &registry, select, deadline)?;
    project(&mut read.windows, &read.states, &read.native);
    let Some(id) = window_id::encode(frame.bus_name(), frame.path()) else {
        return Ok(None);
    };
    let found = read
        .windows
        .into_iter()
        .zip(read.states)
        .find(|(window, _)| window.info.id == id)
        .map(|(window, mut state)| {
            let found = window
                .info
                .process_instance
                .as_deref()
                .map(|instance| ProcessIdentity::new(window.info.pid, instance));
            state.owner = owner_of(found.as_ref(), owner);
            (window, state)
        });
    require_frame_or_answers(found, &read.outcomes)
}

/// A frame that is not listed proves the window closed only when every
/// frame read of its application answered.
pub(crate) fn require_frame_or_answers<T>(
    found: Option<T>,
    outcomes: &[AppOutcome],
) -> Result<Option<T>, AdapterError> {
    if found.is_none()
        && outcomes
            .iter()
            .any(|outcome| outcome.read == RootRead::TimedOut)
    {
        require_complete_frames(RootRead::TimedOut)?;
    }
    Ok(found)
}

#[cfg(test)]
#[path = "surface_read_tests.rs"]
mod tests;
