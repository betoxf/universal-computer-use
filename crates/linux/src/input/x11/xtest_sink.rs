use agent_desktop_core::{AdapterError, Deadline, ErrorCode};
use std::os::fd::AsFd;
use std::time::{Duration, Instant};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::Event;
use x11rb::protocol::xkb::{ConnectionExt as _, ID};
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, Window};
use x11rb::protocol::xtest::{self, ConnectionExt as _};
use x11rb::rust_connection::RustConnection;

use super::io_cutoff::IoCutoff;
use super::key_settle;

use super::pointer_read::PointerRead;
use super::receiver_read::{Receiver, ReceiverRead};

use super::sink_error::SinkError;

use crate::input::held_scope::{HeldScope, unrecorded};
use crate::input::keyboard::keymap::Keymap;
use crate::input::keyboard::keymap_edit::KeymapEdit;
use crate::system::display::session_route::refused_before_delivery;

const KEY_PRESS: u8 = 2;
const KEY_RELEASE: u8 = 3;
const BUTTON_PRESS: u8 = 4;
const BUTTON_RELEASE: u8 = 5;
const MOTION_NOTIFY: u8 = 6;
const ABSOLUTE_MOTION: u8 = 0;
const NO_DEVICE: u8 = 0;
const IMMEDIATELY: u32 = 0;
const POINTER_ROOT: u32 = 1;
const MAX_DEPTH: usize = 64;

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wire {
    Edge,
    Read,
    Focus,
}

#[cfg(test)]
pub(crate) type WireHook = Box<dyn FnMut(Wire, &XtestSink) -> Result<(), SinkError> + Send>;

pub(crate) struct XtestSink {
    display: String,
    connection: RustConnection,
    root: Window,
    keycodes: (u8, u8),
    xkb_ready: bool,
    _cutoff: IoCutoff,
    #[cfg(test)]
    hook: Option<WireHook>,
}

fn request(error: impl std::fmt::Display) -> SinkError {
    SinkError::Request(error.to_string())
}

fn no_xtest() -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionNotSupported,
        "The display server has no XTEST extension, so input cannot be synthesised",
    )
    .with_suggestion("Use the semantic action instead of the --headed route")
    .with_details(serde_json::json!({ "physical_delivery_started": false }))
    .with_disposition(agent_desktop_core::DeliverySemantics::not_delivered())
}

fn unreachable_display(display: &str, error: impl std::fmt::Display) -> AdapterError {
    refused_before_delivery(crate::system::display::display_error::display_cause_error(
        &crate::system::display::display_error::DisplayCause::Refused {
            detail: format!("{display}: {error}"),
        },
    ))
}

fn open_connection(
    display: &str,
    cutoff_after: Duration,
) -> Result<(RustConnection, usize, IoCutoff), AdapterError> {
    let started = Instant::now();
    let (connection, screen) = crate::system::x11::connect(display).map_err(|error| {
        crate::system::display::fault_error(
            display,
            Some(crate::system::x11::fault_of_connect(&error)),
        )
    })?;
    let cutoff = IoCutoff::arm(
        connection.stream().as_fd(),
        cutoff_after.saturating_sub(started.elapsed()),
    )
    .map_err(|error| {
        AdapterError::internal(format!("The display cutoff could not be armed: {error}"))
    })?;
    Ok((connection, screen, cutoff))
}

impl XtestSink {
    pub(crate) fn connect(
        display: &str,
        deadline: Deadline,
        cutoff_after: Duration,
    ) -> Result<Self, AdapterError> {
        let name = display.to_owned();
        let pending = crate::system::x11::start(move || Self::open(&name, cutoff_after));
        pending.finish(deadline).unwrap_or_else(|| {
            Err(crate::system::display::display_error::display_cause_error(
                &crate::system::display::display_error::DisplayCause::Silent,
            )
            .with_disposition(agent_desktop_core::DeliverySemantics::not_delivered()))
        })
    }

    fn open(display: &str, cutoff_after: Duration) -> Result<Self, AdapterError> {
        let (connection, screen, cutoff) =
            open_connection(display, cutoff_after).map_err(refused_before_delivery)?;
        let has_xtest = connection
            .extension_information(xtest::X11_EXTENSION_NAME)
            .map_err(|error| unreachable_display(display, error))?
            .is_some();
        if !has_xtest {
            return Err(no_xtest());
        }
        let setup = connection.setup();
        let root = setup
            .roots
            .get(screen)
            .ok_or_else(|| unreachable_display(display, "no screen"))?
            .root;
        let keycodes = (setup.min_keycode, setup.max_keycode);
        Ok(Self {
            display: display.to_owned(),
            connection,
            root,
            keycodes,
            xkb_ready: false,
            _cutoff: cutoff,
            #[cfg(test)]
            hook: None,
        })
    }

    #[cfg(test)]
    pub(crate) fn on_wire(mut self, hook: WireHook) -> Self {
        self.hook = Some(hook);
        self
    }

    #[cfg(test)]
    fn before_wire(&mut self, kind: Wire) -> Result<(), SinkError> {
        let Some(mut hook) = self.hook.take() else {
            return Ok(());
        };
        let verdict = hook(kind, self);
        self.hook = Some(hook);
        verdict
    }

    #[cfg(test)]
    pub(crate) fn sever(&self) {
        let _ = rustix::net::shutdown(self.connection.stream(), rustix::net::Shutdown::Both);
    }

    fn fake(&self, kind: u8, detail: u8, x: i16, y: i16) -> Result<(), SinkError> {
        self.connection
            .xtest_fake_input(kind, detail, IMMEDIATELY, self.root, x, y, NO_DEVICE)
            .map_err(request)?;
        self.connection.flush().map_err(|_| SinkError::Closed)
    }

    fn text_state(&mut self) -> Result<Keymap, SinkError> {
        if !self.xkb_ready {
            let reply = self
                .connection
                .xkb_use_extension(1, 0)
                .map_err(request)?
                .reply()
                .map_err(request)?;
            if !reply.supported {
                return Err(SinkError::Request(
                    "The display server has no compatible XKB extension".into(),
                ));
            }
            self.xkb_ready = true;
        }
        let state = self
            .connection
            .xkb_get_state(ID::USE_CORE_KBD.into())
            .map_err(request)?
            .reply()
            .map_err(request)?;
        Ok(Keymap {
            group: state.group.into(),
            modifiers: state.mods.into(),
            ..Keymap::default()
        })
    }

    pub(crate) fn scope(&self) -> Result<HeldScope, AdapterError> {
        if crate::input::held_scope::x11_socket_path(&self.display).is_none() {
            return Err(unrecorded(
                "the display is not a local socket, so its server has no proof of identity",
            ));
        }
        let peer = rustix::net::sockopt::socket_peercred(self.connection.stream())
            .ok()
            .and_then(|credentials| u32::try_from(credentials.pid.as_raw_nonzero().get()).ok())
            .and_then(crate::system::process::process_facts::peer_instance)
            .ok_or_else(|| unrecorded("the display server's process instance could not be read"))?;
        Ok(HeldScope::x11(&self.display, &peer))
    }

    pub(crate) fn key(&mut self, code: u8, down: bool) -> Result<(), SinkError> {
        #[cfg(test)]
        self.before_wire(Wire::Edge)?;
        let sent = self.fake(if down { KEY_PRESS } else { KEY_RELEASE }, code, 0, 0);
        key_settle::mark_key_sent();
        sent
    }

    pub(crate) fn button(&mut self, code: u8, down: bool) -> Result<(), SinkError> {
        #[cfg(test)]
        self.before_wire(Wire::Edge)?;
        self.fake(if down { BUTTON_PRESS } else { BUTTON_RELEASE }, code, 0, 0)
    }

    pub(crate) fn move_to(&mut self, x: i16, y: i16) -> Result<(), SinkError> {
        #[cfg(test)]
        self.before_wire(Wire::Edge)?;
        self.fake(MOTION_NOTIFY, ABSOLUTE_MOTION, x, y)
    }

    pub(crate) fn round_trip(&mut self) -> Result<(), SinkError> {
        self.connection
            .get_input_focus()
            .map_err(request)?
            .reply()
            .map_err(request)?;
        while let Some(event) = self.connection.poll_for_event().map_err(request)? {
            if let Event::Error(error) = event {
                return Err(request(format!("{error:?}")));
            }
        }
        Ok(())
    }

    pub(crate) fn pointer(&mut self) -> Result<PointerRead, SinkError> {
        #[cfg(test)]
        self.before_wire(Wire::Read)?;
        let reply = self
            .connection
            .query_pointer(self.root)
            .map_err(request)?
            .reply()
            .map_err(request)?;
        Ok(PointerRead {
            x: i32::from(reply.root_x),
            y: i32::from(reply.root_y),
            mask: u16::from(reply.mask),
        })
    }

    pub(crate) fn keys_down(&mut self) -> Result<[u8; 32], SinkError> {
        #[cfg(test)]
        self.before_wire(Wire::Read)?;
        let reply = self
            .connection
            .query_keymap()
            .map_err(request)?
            .reply()
            .map_err(request)?;
        <[u8; 32]>::try_from(reply.keys.as_slice()).map_err(request)
    }

    pub(crate) fn keymap(&mut self) -> Result<Keymap, SinkError> {
        let count = self.keycodes.1 - self.keycodes.0 + 1;
        let keys = self
            .connection
            .get_keyboard_mapping(self.keycodes.0, count)
            .map_err(request)?
            .reply()
            .map_err(request)?;
        let modifiers = self
            .connection
            .get_modifier_mapping()
            .map_err(request)?
            .reply()
            .map_err(request)?;
        let state = self.text_state()?;
        let mut map = Keymap::new(
            self.keycodes.0,
            keys.keysyms_per_keycode,
            keys.keysyms,
            u8::try_from(modifiers.keycodes.len() / 8).map_err(request)?,
            modifiers.keycodes,
        );
        map.group = state.group;
        map.modifiers = state.modifiers;
        Ok(map)
    }

    pub(crate) fn ensure_text_state(&mut self) -> Result<(), AdapterError> {
        self.keymap()
            .map_err(SinkError::into_adapter)?
            .ensure_text_state()
    }

    pub(crate) fn edit_keymap(&mut self, edit: &KeymapEdit) -> Result<(), SinkError> {
        #[cfg(test)]
        self.before_wire(Wire::Edge)?;
        let width = u8::try_from(edit.keysyms.len()).map_err(request)?;
        self.connection
            .change_keyboard_mapping(1, edit.keycode, width, &edit.keysyms)
            .map_err(request)?;
        self.connection.flush().map_err(|_| SinkError::Closed)
    }

    pub(crate) fn receiver(&mut self, client: u32) -> Result<ReceiverRead, SinkError> {
        #[cfg(test)]
        self.before_wire(Wire::Focus)?;
        let atom = self
            .connection
            .intern_atom(true, b"_NET_ACTIVE_WINDOW")
            .map_err(request)?
            .reply()
            .map_err(request)?
            .atom;
        let active = if atom == 0 {
            None
        } else {
            self.connection
                .get_property(false, self.root, atom, AtomEnum::WINDOW, 0, 1)
                .map_err(request)?
                .reply()
                .map_err(request)?
                .value32()
                .and_then(|mut values| values.next())
                .filter(|window| *window != 0)
        };
        let mut at = self
            .connection
            .get_input_focus()
            .map_err(request)?
            .reply()
            .map_err(request)?
            .focus;
        let mut receiver = Receiver::Elsewhere;
        for _ in 0..MAX_DEPTH {
            if at == client {
                receiver = Receiver::InTarget;
                break;
            }
            if at <= POINTER_ROOT || at == self.root {
                break;
            }
            match self.connection.query_tree(at).map_err(request)?.reply() {
                Ok(tree) => at = tree.parent,
                Err(_) => {
                    receiver = Receiver::Unknown;
                    break;
                }
            }
        }
        Ok(ReceiverRead { active, receiver })
    }

    pub(crate) fn root_size(&mut self) -> Result<(u16, u16), SinkError> {
        let reply = self
            .connection
            .get_geometry(self.root)
            .map_err(request)?
            .reply()
            .map_err(request)?;
        Ok((reply.width, reply.height))
    }
}

#[cfg(test)]
#[path = "xtest_sink_tests.rs"]
mod tests;
