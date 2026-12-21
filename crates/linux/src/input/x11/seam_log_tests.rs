//! A real X server with an independent logger of every key, button and motion
//! edge. A logger window covers the screen and selects those edges, so the
//! log is what the server delivered, not what a sink said it sent.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use agent_desktop_core::{AdapterError, Deadline};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    ChangeKeyboardControlAux, ConnectionExt, CreateWindowAux, EventMask, WindowClass,
};
use x11rb::wrapper::ConnectionExt as WrapperExt;

use super::session::{CallEnv, run_journaled};
use super::worker_slot::WorkerSlot;
use super::xtest_sink::{WireHook, XtestSink};
use crate::input::deliver::{Delivery, Gate};
use crate::input::held_scope::HeldScope;
use crate::input::plan::Plan;
use crate::input::step::Step;
use crate::system::x11::seam::Seam;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Recorded {
    Key(u8, bool),
    Button(u8, bool),
    Move(i16, i16),
    Remapped,
}

pub(crate) struct Logged {
    pub(crate) seam: Seam,
    seen: RefCell<Vec<Recorded>>,
}

impl Logged {
    pub(crate) fn start() -> Self {
        let seam = Seam::start();
        let connection = &seam.connection;
        let setup = connection.setup();
        let screen = &setup.roots[0];
        let (width, height) = (screen.width_in_pixels, screen.height_in_pixels);
        connection
            .change_keyboard_control(
                &ChangeKeyboardControlAux::new()
                    .auto_repeat_mode(x11rb::protocol::xproto::AutoRepeatMode::OFF),
            )
            .expect("sent")
            .check()
            .expect("autorepeat off");
        let window = connection.generate_id().expect("id");
        let mask = EventMask::KEY_PRESS
            | EventMask::KEY_RELEASE
            | EventMask::BUTTON_PRESS
            | EventMask::BUTTON_RELEASE
            | EventMask::POINTER_MOTION;
        connection
            .create_window(
                0,
                window,
                seam.root,
                0,
                0,
                width,
                height,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new().event_mask(mask),
            )
            .expect("sent")
            .check()
            .expect("logger window created");
        connection.map_window(window).expect("mapped");
        connection
            .warp_pointer(0u32, seam.root, 0, 0, 0, 0, 320, 240)
            .expect("warped");
        connection.flush().expect("flushed");
        let logged = Self {
            seam,
            seen: RefCell::default(),
        };
        let mut primer = logged.sink();
        primer.keymap().expect("a keymap");
        primer.move_to(320, 240).expect("centred");
        primer.round_trip().expect("flushed");
        logged.events();
        logged.seen.borrow_mut().clear();
        logged
    }

    pub(crate) fn display(&self) -> &str {
        &self.seam.server.display
    }

    pub(crate) fn root_size(&self) -> (u16, u16) {
        let screen = &self.seam.connection.setup().roots[0];
        (screen.width_in_pixels, screen.height_in_pixels)
    }

    pub(crate) fn sink(&self) -> XtestSink {
        XtestSink::connect(self.display(), deadline(15_000), Duration::from_secs(60))
            .expect("an XTEST sink")
    }

    pub(crate) fn sink_with(&self, hook: WireHook) -> XtestSink {
        self.sink().on_wire(hook)
    }

    pub(crate) fn scope(&self) -> HeldScope {
        self.sink().scope().expect("a scope")
    }

    pub(crate) fn run(
        &self,
        plans: Vec<Plan>,
        gate: Gate<'_>,
        deadline: Deadline,
        slot: Option<Arc<WorkerSlot>>,
        hook: Option<WireHook>,
    ) -> Result<Delivery, AdapterError> {
        self.run_journaled_in(Some(scratch_root()), plans, gate, deadline, slot, hook)
    }

    pub(crate) fn run_journaled_in(
        &self,
        journal_root: Option<PathBuf>,
        plans: Vec<Plan>,
        gate: Gate<'_>,
        deadline: Deadline,
        slot: Option<Arc<WorkerSlot>>,
        hook: Option<WireHook>,
    ) -> Result<Delivery, AdapterError> {
        let display = self.display().to_owned();
        run_journaled(
            move || {
                let sink = XtestSink::connect(&display, deadline, Duration::from_secs(60))?;
                Ok(match hook {
                    Some(hook) => sink.on_wire(hook),
                    None => sink,
                })
            },
            plans,
            gate,
            CallEnv {
                deadline,
                journal_root,
                slot: slot.unwrap_or_default(),
                release_on_signal: false,
                lease: None,
            },
        )
    }

    pub(crate) fn events(&self) -> Vec<Recorded> {
        self.seam
            .connection
            .get_input_focus()
            .expect("sent")
            .reply()
            .expect("synced");
        let mut seen = self.seen.borrow_mut();
        while let Some(event) = self.seam.connection.poll_for_event().expect("alive") {
            match event {
                Event::KeyPress(key) => seen.push(Recorded::Key(key.detail, true)),
                Event::KeyRelease(key) => seen.push(Recorded::Key(key.detail, false)),
                Event::ButtonPress(button) => seen.push(Recorded::Button(button.detail, true)),
                Event::ButtonRelease(button) => seen.push(Recorded::Button(button.detail, false)),
                Event::MotionNotify(motion) => {
                    seen.push(Recorded::Move(motion.root_x, motion.root_y));
                }
                Event::MappingNotify(mapping)
                    if mapping.request == x11rb::protocol::xproto::Mapping::KEYBOARD
                        && mapping.count == 1 =>
                {
                    seen.push(Recorded::Remapped);
                }
                _ => {}
            }
        }
        seen.clone()
    }

    pub(crate) fn watch(&self, window: u32) {
        self.seam
            .connection
            .change_window_attributes(
                window,
                &x11rb::protocol::xproto::ChangeWindowAttributesAux::new().event_mask(
                    EventMask::KEY_PRESS | EventMask::KEY_RELEASE | EventMask::BUTTON_PRESS,
                ),
            )
            .expect("sent")
            .check()
            .expect("window watched");
    }

    pub(crate) fn activate(&self, window: u32) {
        activate_window(&self.seam.connection, self.seam.root, window);
    }

    pub(crate) fn wait_for(&self, done: impl Fn(&[Recorded]) -> bool) {
        let started = std::time::Instant::now();
        while started.elapsed() < Duration::from_secs(5) {
            if done(&self.events()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the server never showed the expected input");
    }

    pub(crate) fn keysyms_of(&self, keycode: u8) -> Vec<u32> {
        self.sink()
            .keymap()
            .expect("a keymap")
            .keysyms_of(keycode)
            .expect("a row for the keycode")
    }

    pub(crate) fn key_is_down(&self, keycode: u8) -> bool {
        let keys = self.sink().keys_down().expect("a keymap read");
        keys[usize::from(keycode / 8)] & (1 << (keycode % 8)) != 0
    }

    pub(crate) fn button_is_down(&self, button: u8) -> bool {
        let mask = self.sink().pointer().expect("a pointer read").mask;
        mask & (0x80 << button) != 0
    }
}

pub(crate) fn scratch_root() -> PathBuf {
    crate::system::test_support::scratch_dir::ScratchDir::new("ad-seam-journal").into_path()
}

pub(crate) fn deadline(ms: u64) -> Deadline {
    Deadline::detached_after(ms).expect("deadline")
}

/// The budget of a call that must finish: far above what a real X server needs,
/// so a loaded host cannot turn a slow answer into a timeout.
pub(crate) fn roomy() -> Deadline {
    deadline(30_000)
}

pub(crate) fn tap_plan(code: u8) -> Plan {
    Plan {
        steps: vec![
            Step::Key { code, down: true },
            Step::Key { code, down: false },
        ],
        release_origin: None,
        receiver: None,
    }
}

pub(crate) fn drag_plan() -> Plan {
    Plan {
        steps: vec![
            Step::MoveTo { x: 10, y: 10 },
            Step::Button {
                code: 1,
                down: true,
            },
            Step::MoveTo { x: 20, y: 20 },
            Step::MoveTo { x: 30, y: 30 },
            Step::Button {
                code: 1,
                down: false,
            },
        ],
        release_origin: Some((10, 10)),
        receiver: None,
    }
}

pub(crate) fn activate_window(connection: &impl Connection, root: u32, window: u32) {
    let atom = connection
        .intern_atom(false, b"_NET_ACTIVE_WINDOW")
        .expect("sent")
        .reply()
        .expect("atom")
        .atom;
    connection
        .change_property32(
            x11rb::protocol::xproto::PropMode::REPLACE,
            root,
            atom,
            x11rb::protocol::xproto::AtomEnum::WINDOW,
            &[window],
        )
        .expect("active set");
    connection
        .set_input_focus(
            x11rb::protocol::xproto::InputFocus::PARENT,
            window,
            x11rb::CURRENT_TIME,
        )
        .expect("focus set");
    connection.flush().expect("flushed");
    connection
        .get_input_focus()
        .expect("sent")
        .reply()
        .expect("synced");
}
