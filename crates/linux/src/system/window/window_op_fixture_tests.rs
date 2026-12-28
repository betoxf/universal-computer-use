use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::Arc;

use agent_desktop_core::{Deadline, ProcessId, ProcessIdentity, Rect, WindowInfo, WindowState};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, PropMode};
use x11rb::wrapper::ConnectionExt as WrapperExt;

pub(super) use super::wm::{Mode, facts};
use super::wm::{Wm, atoms_of, publish};
use crate::system::bus::window_id;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::process::process_facts;
use crate::system::process::process_lookup::Lookup;
use crate::system::registry::listed_window::ListedWindow;
use crate::system::window::native_correlation::fixture::{Shape, frame};
use crate::system::window::native_correlation::without_ghosts;
use crate::system::window::surface_read::{owner_of, without_helpers};
use crate::system::window::surface_state::{SurfaceEvidence, SurfaceState, surface_states};
use crate::system::window::window_op::{TxnParts, WindowTxn};
use crate::system::window::window_op_hold::PlaceStore;
use crate::system::x11::control::control_send::WindowWrite;
use crate::system::x11::control::window_facts::WindowFacts;
use crate::system::x11::seam::Seam;
use crate::system::x11::{DisplayReader, X11Read};
use crate::tree::Extents;

pub(super) const TITLE: &str = "Doc";

#[derive(Default)]
pub(super) struct Script {
    pub(super) replaced_after_reads: Option<usize>,
    pub(super) destroy_after_first_read: bool,
    pub(super) unreadable_after_reads: Option<usize>,
    pub(super) other_client_after_reads: Option<usize>,
}

pub(super) struct Rig {
    pub(super) seam: Seam,
    pub(super) caps: Arc<SessionCapabilities>,
    pub(super) child: Child,
    pub(super) windows: Vec<u32>,
    pub(super) instance: String,
    pub(super) places: PathBuf,
    wm: Option<Wm>,
}

fn sleeper() -> Child {
    Command::new("sleep")
        .arg("60")
        .spawn()
        .expect("sleep starts")
}

impl Rig {
    pub(super) fn new(mode: Mode, start: WindowFacts) -> Self {
        Self::with_windows(mode, start, 1, true)
    }

    pub(super) fn unmanaged(start: WindowFacts) -> Self {
        Self::with_windows(Mode::Obey, start, 1, false)
    }

    pub(super) fn with_windows(
        mode: Mode,
        start: WindowFacts,
        count: usize,
        managed: bool,
    ) -> Self {
        let seam = Seam::start();
        let child = sleeper();
        let instance = process_facts::read(child.id())
            .expect("the child is readable")
            .instance;
        let windows: Vec<u32> = (0..count).map(|_| seam.window(child.id())).collect();
        let name = seam.atom("_NET_WM_NAME");
        let utf8 = seam.atom("UTF8_STRING");
        for window in &windows {
            seam.connection
                .change_property8(PropMode::REPLACE, *window, name, utf8, TITLE.as_bytes())
                .expect("title set");
            publish(&seam.connection, *window, &atoms_of(&seam), &start);
        }
        let mut wm = None;
        if managed {
            let check = seam.window(0);
            let check_atom = seam.atom("_NET_SUPPORTING_WM_CHECK");
            for holder in [seam.root, check] {
                seam.connection
                    .change_property32(
                        PropMode::REPLACE,
                        holder,
                        check_atom,
                        AtomEnum::WINDOW,
                        &[check],
                    )
                    .expect("check set");
            }
            let list = seam.atom("_NET_CLIENT_LIST");
            seam.connection
                .change_property32(
                    PropMode::REPLACE,
                    seam.root,
                    list,
                    AtomEnum::WINDOW,
                    &windows,
                )
                .expect("client list set");
            seam.connection.flush().expect("flushed");
            wm = Some(Wm::start(
                &seam.server.display,
                windows.clone(),
                mode,
                start,
            ));
        }
        let caps = Arc::new(seam.caps());
        let places =
            crate::system::test_support::scratch_dir::ScratchDir::new("ad-op-places").into_path();
        Self {
            seam,
            caps,
            child,
            windows,
            instance,
            places,
            wm,
        }
    }

    pub(super) fn remember(&self, place: Extents) {
        let alive = |_: u32, _: &str| true;
        PlaceStore::at(self.places.clone())
            .save(
                self.windows[0],
                self.child.id(),
                &self.instance,
                place,
                &alive,
            )
            .expect("a place is kept");
    }

    pub(super) fn remembered(&self) -> Option<Extents> {
        PlaceStore::at(self.places.clone()).load(self.windows[0], &self.instance)
    }

    pub(super) fn set_shadow(&self, shadow: (i32, i32, i32, i32)) {
        let atom = self.seam.atom("_GTK_FRAME_EXTENTS");
        let (left, top, right, bottom) = shadow;
        let values = [left, right, top, bottom].map(|side| side as u32);
        self.seam
            .connection
            .change_property32(
                PropMode::REPLACE,
                self.windows[0],
                atom,
                AtomEnum::CARDINAL,
                &values,
            )
            .expect("shadow set");
        self.seam.connection.flush().expect("flushed");
    }

    pub(super) fn written(&self) -> Vec<WindowWrite> {
        let read = || {
            self.wm
                .as_ref()
                .map(|wm| wm.written.lock().expect("log").clone())
                .unwrap_or_default()
        };
        let mut seen = read();
        for _ in 0..8 {
            std::thread::sleep(std::time::Duration::from_millis(40));
            let next = read();
            if next == seen {
                break;
            }
            seen = next;
        }
        seen
    }

    pub(super) fn targets(&self) -> Vec<u32> {
        self.wm
            .as_ref()
            .map(|wm| wm.targets.lock().expect("targets").clone())
            .unwrap_or_default()
    }

    pub(super) fn set_active(&self, window: u32) {
        let atom = self.seam.atom("_NET_ACTIVE_WINDOW");
        self.seam
            .connection
            .change_property32(
                PropMode::REPLACE,
                self.seam.root,
                atom,
                AtomEnum::WINDOW,
                &[window],
            )
            .expect("active set");
        self.seam.connection.flush().expect("flushed");
    }

    pub(super) fn window_info(&self) -> WindowInfo {
        WindowInfo {
            id: window_id::encode(":1.7", "/org/a11y/atspi/accessible/5").expect("an id"),
            title: TITLE.to_owned(),
            app: "app".to_owned(),
            pid: ProcessId::new(self.child.id()),
            process_instance: Some(self.instance.clone()),
            bounds: None,
            state: WindowState::default(),
        }
    }

    pub(super) fn frames(&self, active: &[bool]) -> Vec<ListedWindow> {
        active
            .iter()
            .map(|active| {
                let mut listed = frame(self.child.id(), TITLE, Shape::Shown, *active);
                listed.info.process_instance = Some(self.instance.clone());
                listed
            })
            .collect()
    }

    pub(super) fn wayland(&mut self) {
        self.caps = Arc::new(SessionCapabilities::for_test(
            DesktopTransport::Wayland("/run/user/1000/wayland-0".into()),
            Some(&self.seam.server.display),
        ));
    }

    pub(super) fn txn<'a>(
        &'a self,
        frames: &'a [ListedWindow],
        index: usize,
        deadline: Deadline,
    ) -> WindowTxn<'a> {
        self.scripted(frames, index, deadline, Script::default())
    }

    pub(super) fn scripted<'a>(
        &'a self,
        frames: &'a [ListedWindow],
        index: usize,
        deadline: Deadline,
        script: Script,
    ) -> WindowTxn<'a> {
        let stored = frames[index]
            .info
            .process_instance
            .as_deref()
            .map(|instance| ProcessIdentity::new(self.child.id(), instance));
        let caps = self.caps.clone();
        let pid = self.child.id();
        let reads = std::cell::Cell::new(0usize);
        let window = self.windows[0];
        let connection = &self.seam.connection;
        let read = move || {
            let call = reads.get();
            reads.set(call + 1);
            let native = DisplayReader::new(&caps)
                .start_control_read()
                .finish(deadline)
                .unwrap_or(X11Read::Unavailable);
            let (kept, endpoint) = without_helpers(frames.to_vec(), &caps, &native, deadline)?;
            let kept = without_ghosts(kept, &native);
            let states = surface_states(
                &kept,
                &SurfaceEvidence {
                    native: &native,
                    desktops: None,
                    stack: None,
                    endpoint,
                    generation: caps.generation(),
                },
            );
            let target = &frames[index].info.id;
            let Some(mut state) = kept
                .iter()
                .zip(states)
                .find_map(|(listed, state)| (listed.info.id == *target).then_some(state))
            else {
                return Ok(SurfaceState::gone());
            };
            let found = match process_facts::lookup(pid) {
                Lookup::Found(live) => Some(ProcessIdentity::new(pid, live.instance)),
                _ => None,
            };
            state.owner = owner_of(found.as_ref(), stored.as_ref());
            if script
                .replaced_after_reads
                .is_some_and(|after| call >= after)
            {
                state.owner = crate::system::window::surface_state::Owner::Replaced;
            }
            if script
                .unreadable_after_reads
                .is_some_and(|after| call >= after)
            {
                state.correlation = X11Read::Unavailable;
            }
            if script
                .other_client_after_reads
                .is_some_and(|after| call >= after)
            {
                state.correlation = X11Read::Ready(
                    crate::system::window::native_correlation::NativeCorrelation::UniqueBijection(
                        0xdead,
                    ),
                );
            }
            if script.destroy_after_first_read && call == 0 {
                let _ = connection.destroy_window(window);
                let _ = connection.flush();
            }
            Ok(state)
        };
        WindowTxn::new(
            TxnParts {
                caps: self.caps.clone(),
                owner: ProcessIdentity::new(self.child.id(), self.instance.clone()),
                deadline,
                places: Some(PlaceStore::at(self.places.clone())),
                displays: Some(vec![Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 1280.0,
                    height: 800.0,
                }]),
            },
            Box::new(read),
        )
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.places);
    }
}
