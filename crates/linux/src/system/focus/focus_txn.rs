use crate::system::x11::stacking::types::StackingSnapshot;
use std::{cell::RefCell, sync::Arc, time::Duration};

use agent_desktop_core::{AdapterError, Deadline, SignalFilter, WaitWakeup, WindowInfo};

use crate::system::bus::bus_deadline::within;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::focus::focus_frame_view::FrameView;
use crate::system::focus::restore_minimized::{self, Lifted};
use crate::system::menu::menu_wait;
use crate::system::window::native_correlation::NativeCorrelation;
use crate::system::window::surface_read::read_surface;
use crate::system::window::surface_share::{forget_shared, remember_surface};
use crate::system::window::surface_state::{SurfaceState, frame_state};
use crate::system::x11::control::ActivateError;
use crate::system::x11::control::ControlError;
use crate::system::x11::control::activate::active_window_within;
use crate::system::x11::control::control_send::activate_window;
use crate::system::x11::stacking::types::StackingSource;
use crate::system::x11::{ClientList, DisplayReader, X11Read};
use crate::system::{SharedBus, bus::window_id};
use crate::tree::surfaces::top_level::is_dialog_role;
use crate::tree::vocabulary::states::{ACTIVE, MODAL, SHOWING, StateBits};
use crate::tree::{AtspiElement, list_children, read_node};

#[path = "focus_send.rs"]
pub(in crate::system) mod focus_send;

const ACTIVE_READ: Duration = Duration::from_millis(500);
const WAKE_POLL: Duration = Duration::from_millis(100);

/// The live desktop `focus_window` reads and writes: the accessibility bus
/// for the frame and the display server for the window manager.
pub(in crate::system) struct FocusTxn<'a> {
    bus: &'a SharedBus,
    frame: AtspiElement,
    owner: agent_desktop_core::ProcessIdentity,
    stored: Option<agent_desktop_core::ProcessIdentity>,
    deadline: Deadline,
    caps: Arc<SessionCapabilities>,
    wake: RefCell<Option<crate::system::signal::subscription::Subscription>>,
}

impl<'a> FocusTxn<'a> {
    pub(in crate::system) fn new(
        bus: &'a SharedBus,
        win: &WindowInfo,
        caps: Arc<SessionCapabilities>,
        deadline: Deadline,
    ) -> Result<Self, AdapterError> {
        let (bus_name, path) = window_id::decode(&win.id)?;
        Ok(Self {
            bus,
            frame: AtspiElement::new(bus_name, path, win.pid.get()),
            owner: agent_desktop_core::ProcessIdentity::new(
                win.pid,
                win.process_instance.clone().unwrap_or_default(),
            ),
            stored: win
                .process_instance
                .clone()
                .map(|instance| agent_desktop_core::ProcessIdentity::new(win.pid, instance)),
            deadline,
            caps,
            wake: RefCell::new(None),
        })
    }
}

impl FocusTxn<'_> {
    fn any_app_frame(&self, wanted: impl Fn(&str, &[u32]) -> bool) -> bool {
        !self.app_frames(wanted, 1).is_empty()
    }

    fn app_frames(&self, wanted: impl Fn(&str, &[u32]) -> bool, most: usize) -> Vec<AtspiElement> {
        frames_where(
            self.bus,
            self.deadline,
            self.frame.pid(),
            Some(self.frame.bus_name()),
            wanted,
            most,
            false,
        )
        .unwrap_or_default()
    }
}

/// The frames of the application on `scope`, or of every application when it
/// is `None`, whose states pass `wanted`, at most `most`. `None` when the
/// registry cannot be read, or when `complete` is set and any frame cannot be
/// read; a frame that cannot be read is skipped when `complete` is not set.
pub(super) fn frames_where(
    bus: &SharedBus,
    deadline: Deadline,
    pid: u32,
    scope: Option<&str>,
    wanted: impl Fn(&str, &[u32]) -> bool,
    most: usize,
    complete: bool,
) -> Option<Vec<AtspiElement>> {
    let shared = bus.get(deadline).ok()?;
    within(deadline, async {
        let mut found = Vec::new();
        let roots = AtspiElement::new(
            crate::system::REGISTRY_SERVICE,
            crate::system::REGISTRY_ROOT_PATH,
            pid,
        );
        let apps = list_children(shared.inner(), &roots).await?;
        for (bus_name, path) in apps {
            if scope.is_some_and(|scope| bus_name != scope) {
                continue;
            }
            let app = AtspiElement::new(bus_name.clone(), path, pid);
            let frames = match list_children(shared.inner(), &app).await {
                Ok(frames) => frames,
                Err(_) if complete => return Ok(None),
                Err(_) => continue,
            };
            for (frame_bus, frame_path) in frames {
                let frame = AtspiElement::new(frame_bus, frame_path, pid);
                let node = match read_node(shared.inner(), &frame).await {
                    Ok(node) => node,
                    Err(_) if complete => return Ok(None),
                    Err(_) => continue,
                };
                let Some(states) = node.traits.states.present() else {
                    if complete {
                        return Ok(None);
                    }
                    continue;
                };
                if wanted(frame.path(), states) {
                    found.push(frame);
                    if found.len() >= most {
                        return Ok(Some(found));
                    }
                }
            }
        }
        Ok(Some(found))
    })
    .ok()
    .flatten()
}

/// Every frame of the session that reports itself active, as bus name and
/// path. `None` when the registry cannot be read or any frame's state cannot
/// be read, so a partial scan never stands in for the whole session.
pub(super) fn session_active_frames(
    bus: &SharedBus,
    pid: u32,
    deadline: Deadline,
) -> Option<Vec<(String, String)>> {
    let frames = frames_where(
        bus,
        deadline,
        pid,
        None,
        |_, states| StateBits::new(states).has(ACTIVE),
        usize::MAX,
        true,
    )?;
    Some(
        frames
            .iter()
            .map(|frame| (frame.bus_name().to_owned(), frame.path().to_owned()))
            .collect(),
    )
}

impl FocusTxn<'_> {
    /// Every frame of the session that reports itself active, as bus name and
    /// path. `None` when the registry cannot be read or any frame's state
    /// cannot be read, so a partial scan never stands in for the whole session.
    pub(super) fn active_frames(&self) -> Option<Vec<(String, String)>> {
        session_active_frames(self.bus, self.frame.pid(), self.deadline)
    }

    pub(super) fn own_frame(&self) -> (&str, &str) {
        (self.frame.bus_name(), self.frame.path())
    }

    pub(super) fn arm_wake(&self) {
        if self.wake.borrow().is_some() {
            return;
        }
        let filter = SignalFilter {
            process: Some(self.owner.clone()),
            ..Default::default()
        };
        *self.wake.borrow_mut() = crate::system::signal::subscription::Subscription::open(
            self.bus,
            &filter,
            self.deadline,
        )
        .ok();
    }

    pub(super) fn wait_for_change(&self, deadline: Deadline) {
        let deadline = deadline.capped(WAKE_POLL);
        let mut wake = self.wake.borrow_mut();
        if let Some(subscription) = wake.as_mut() {
            if subscription.wait(deadline).is_ok() {
                return;
            }
            *wake = None;
        }
        std::thread::sleep(deadline.remaining());
    }

    pub(super) fn caps(&self) -> &SessionCapabilities {
        &self.caps
    }

    pub(super) fn frame(&self) -> Result<FrameView, AdapterError> {
        let shared = self.bus.get(self.deadline)?;
        let node = within(self.deadline, async {
            read_node(shared.inner(), &self.frame).await
        })?;
        let state = frame_state(&node.traits.states);
        Ok(FrameView {
            minimized: state.minimized,
            active: state.active,
            modal: state.modal,
            dialog: is_dialog_role(node.traits.role.present()),
        })
    }

    pub(super) fn surface(&self) -> SurfaceState {
        match read_surface(
            self.bus,
            &self.caps,
            &self.frame,
            self.stored.as_ref(),
            self.deadline,
        ) {
            Ok(Some((window, state))) => {
                remember_surface(&self.frame, Some((window, state.clone())));
                state
            }
            Ok(None) => SurfaceState::unread(X11Read::Ready(NativeCorrelation::Incomplete)),
            Err(_) => SurfaceState::unread(X11Read::Unavailable),
        }
    }

    pub(super) fn clients(&self) -> X11Read<ClientList> {
        DisplayReader::new(&self.caps).clients_within(self.deadline)
    }

    pub(super) fn stacking(&self, client: u32) -> X11Read<StackingSnapshot> {
        DisplayReader::new(&self.caps).read_within(client, self.deadline)
    }

    pub(super) fn send(&self, client: u32) -> Result<(), ControlError> {
        activate_window(&self.caps, client, &self.owner, self.deadline, true)
    }

    /// Whether the display server answers a round trip now: a read that came
    /// back short from a server that answers is the manager's evidence, not
    /// the server, missing.
    pub(super) fn display_answers(&self) -> bool {
        let Some(display) = self.caps.x11_control().map(str::to_owned) else {
            return false;
        };
        let pending = crate::system::x11::start(move || DisplayReader::reachable(&display));
        matches!(
            pending.finish(self.deadline.capped(ACTIVE_READ)),
            Some(Ok(()))
        )
    }

    pub(super) fn active(&self) -> Option<u32> {
        active_window_within(&self.caps, ACTIVE_READ)
    }

    pub(super) fn send_untimed(&self, client: u32) -> Result<(), ControlError> {
        activate_window(&self.caps, client, &self.owner, self.deadline, false)
    }

    pub(super) fn switch_desktop(&self, desktop: u32) -> Result<(), ActivateError> {
        forget_shared();
        focus_send::switch_desktop(&self.caps, desktop, self.deadline)
    }

    pub(super) fn input_focus_in(&self, client: u32) -> bool {
        focus_send::input_focus_in(&self.caps, client, self.deadline)
    }

    pub(super) fn menu_open(&self) -> bool {
        menu_wait::open_at(self.bus, &self.frame, self.deadline).unwrap_or(false)
    }

    pub(super) fn app_frame_active(&self) -> bool {
        self.any_app_frame(|_, states| StateBits::new(states).has(ACTIVE))
    }

    pub(super) fn modal_over(&self, client: u32) -> Option<String> {
        focus_send::dialog_over(&self.caps, client, self.deadline)
    }

    /// The title of a modal dialog over `client`: a showing modal frame of
    /// the application whose own window, the one client only it claims, is a
    /// mapped transient of `client`.
    pub(super) fn modal_blocker(&self, client: u32) -> Option<String> {
        let dialogs = focus_send::transient_dialogs(&self.caps, client, self.deadline);
        if dialogs.is_empty() {
            return None;
        }
        let own = self.frame.path();
        let modal = self.app_frames(
            |path, states| {
                let bits = StateBits::new(states);
                path != own && bits.has(SHOWING) && bits.has(MODAL)
            },
            usize::MAX,
        );
        modal.iter().find_map(|frame| {
            let (_, state) = read_surface(self.bus, &self.caps, frame, None, self.deadline)
                .ok()
                .flatten()?;
            let X11Read::Ready(NativeCorrelation::UniqueBijection(window)) = state.correlation
            else {
                return None;
            };
            dialogs
                .iter()
                .find(|(dialog, _)| *dialog == window)
                .map(|(_, title)| title.clone())
        })
    }

    pub(super) fn lift(&self, client: u32) -> Result<Lifted, AdapterError> {
        restore_minimized::lift(&self.caps, client, &self.owner, self.deadline)
    }
}
