//! The Wayland connection of the virtual input devices: the seat and output
//! globals, a round trip that stops at the deadline, and the proof of the
//! compositor process that owns the socket.

use std::os::fd::BorrowedFd;
use std::time::Duration;

use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, ErrorCode};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use serde_json::json;
use wayland_client::backend::WaylandError;
use wayland_client::protocol::wl_callback::{self, WlCallback};
use wayland_client::protocol::wl_output::{self, WlOutput};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};

use crate::input::held_scope::HeldScope;
use crate::system::display::endpoint_socket;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::display::wayland_registry::connect_bounded;
use crate::system::process::process_facts;

const SEAT_VERSION: u32 = 2;
const OUTPUT_VERSION: u32 = 4;
const TRANSPORT: &str = "wayland-virtual";

#[derive(Default)]
pub(super) struct State {
    seats: Vec<(WlSeat, Option<String>)>,
    outputs: Vec<(WlOutput, Option<String>)>,
    globals: Vec<(u32, String, u32)>,
    synced: bool,
}

impl Dispatch<WlSeat, ()> for State {
    fn event(
        state: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Name { name } = event
            && let Some(entry) = state.seats.iter_mut().find(|(known, _)| known == seat)
        {
            entry.1 = Some(name);
        }
    }
}

impl Dispatch<WlOutput, ()> for State {
    fn event(
        state: &mut Self,
        output: &WlOutput,
        event: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = event
            && let Some(entry) = state.outputs.iter_mut().find(|(known, _)| known == output)
        {
            entry.1 = Some(name);
        }
    }
}

impl Dispatch<WlCallback, ()> for State {
    fn event(
        state: &mut Self,
        _: &WlCallback,
        event: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, wl_callback::Event::Done { .. }) {
            state.synced = true;
        }
    }
}

impl Dispatch<WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        _: &WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => state.globals.push((name, interface, version)),
            wl_registry::Event::GlobalRemove { name } => {
                state.globals.retain(|(known, _, _)| *known != name);
            }
            _ => {}
        }
    }
}

pub(super) fn not_available(message: &str, cause: &str) -> AdapterError {
    AdapterError::new(ErrorCode::ActionNotSupported, message)
        .with_details(json!({ "physical_delivery_started": false, "cause": cause }))
        .with_disposition(DeliverySemantics::not_delivered())
}

pub(super) fn transport_failure(what: &str, detail: impl std::fmt::Display) -> AdapterError {
    AdapterError::new(ErrorCode::ActionFailed, format!("{what}: {detail}"))
        .with_disposition(DeliverySemantics::uncertain())
}

fn would_block(error: &WaylandError) -> bool {
    matches!(error, WaylandError::Io(io) if io.kind() == std::io::ErrorKind::WouldBlock)
}

fn wait_readable(fd: BorrowedFd<'_>, deadline: Deadline) -> Result<(), AdapterError> {
    loop {
        deadline.ensure_remaining()?;
        let remaining = deadline.remaining() + Duration::from_millis(1);
        let timeout = Timespec {
            tv_sec: i64::try_from(remaining.as_secs()).unwrap_or(i64::MAX),
            tv_nsec: i64::from(remaining.subsec_nanos()),
        };
        match poll(&mut [PollFd::new(&fd, PollFlags::IN)], Some(&timeout)) {
            Ok(0) => return Err(deadline.timeout_error()),
            Ok(_) => return Ok(()),
            Err(Errno::INTR) => {}
            Err(error) => return Err(transport_failure("The Wayland socket failed", error)),
        }
    }
}

pub(super) struct Link {
    pub(super) connection: Connection,
    registry: WlRegistry,
    queue: EventQueue<State>,
    state: State,
}

impl Link {
    /// Connects to the session's compositor socket and reads its globals, all
    /// inside `deadline`: a socket nobody answers on is the silent cause.
    pub(super) fn connect(deadline: Deadline) -> Result<Self, AdapterError> {
        let caps = SessionCapabilities::current();
        let DesktopTransport::Wayland(path) = caps.desktop() else {
            return Err(not_available(
                "The session has no Wayland compositor socket",
                "wayland_socket_missing",
            ));
        };
        Self::connect_at(path, deadline)
    }

    pub(super) fn connect_at(
        path: &std::path::Path,
        deadline: Deadline,
    ) -> Result<Self, AdapterError> {
        let stream = connect_bounded(path, deadline)?.ok_or_else(|| {
            transport_failure(
                "The Wayland socket cannot be opened",
                "nothing listens there",
            )
        })?;
        stream
            .set_nonblocking(true)
            .map_err(|error| transport_failure("The Wayland socket cannot be set up", error))?;
        let connection = Connection::from_socket(stream)
            .map_err(|error| transport_failure("The Wayland socket cannot be used", error))?;
        let queue = connection.new_event_queue::<State>();
        let registry = connection.display().get_registry(&queue.handle(), ());
        let mut link = Self {
            connection,
            registry,
            queue,
            state: State::default(),
        };
        link.roundtrip(deadline)?;
        let qh = link.handle();
        let globals = link.state.globals.clone();
        for (name, interface, version) in globals {
            match interface.as_str() {
                "wl_seat" => {
                    let seat = link.registry.bind::<WlSeat, _, _>(
                        name,
                        version.min(SEAT_VERSION),
                        &qh,
                        (),
                    );
                    link.state.seats.push((seat, None));
                }
                "wl_output" if version >= OUTPUT_VERSION => {
                    let output =
                        link.registry
                            .bind::<WlOutput, _, _>(name, OUTPUT_VERSION, &qh, ());
                    link.state.outputs.push((output, None));
                }
                _ => {}
            }
        }
        link.roundtrip(deadline)?;
        Ok(link)
    }

    pub(super) fn handle(&self) -> QueueHandle<State> {
        self.queue.handle()
    }

    /// Binds the first advertised global of `I` inside `versions`.
    pub(super) fn bind<I>(&self, versions: std::ops::RangeInclusive<u32>) -> Option<I>
    where
        I: Proxy + 'static,
        State: Dispatch<I, ()>,
    {
        let (name, _, version) = self
            .state
            .globals
            .iter()
            .find(|(_, interface, _)| interface == I::interface().name)?;
        (*versions.start()..=u32::MAX).contains(version).then(|| {
            self.registry.bind::<I, _, _>(
                *name,
                (*version).min(*versions.end()),
                &self.handle(),
                (),
            )
        })
    }

    pub(super) fn flush(&self) -> Result<(), AdapterError> {
        match self.connection.flush() {
            Err(error) if !would_block(&error) => Err(transport_failure(
                "The Wayland socket cannot be written",
                error,
            )),
            _ => Ok(()),
        }
    }

    pub(super) fn roundtrip(&mut self, deadline: Deadline) -> Result<(), AdapterError> {
        self.state.synced = false;
        let _callback = self.connection.display().sync(&self.queue.handle(), ());
        loop {
            self.queue
                .dispatch_pending(&mut self.state)
                .map_err(|error| transport_failure("The compositor reported an error", error))?;
            if self.state.synced {
                return Ok(());
            }
            if let Err(error) = self.connection.flush()
                && !would_block(&error)
            {
                return Err(transport_failure(
                    "The Wayland socket cannot be written",
                    error,
                ));
            }
            let Some(guard) = self.queue.prepare_read() else {
                continue;
            };
            wait_readable(guard.connection_fd(), deadline)?;
            if let Err(error) = guard.read()
                && !would_block(&error)
            {
                return Err(transport_failure(
                    "The Wayland socket cannot be read",
                    error,
                ));
            }
        }
    }

    pub(super) fn seat(&self) -> Result<(WlSeat, String), AdapterError> {
        let named = |(seat, name): &(WlSeat, Option<String>)| {
            (seat.clone(), name.clone().unwrap_or_default())
        };
        let mut seats = self.state.seats.iter().map(named);
        let first = seats.next();
        seats
            .find(|(_, name)| name == "seat0")
            .or(first)
            .ok_or_else(|| not_available("The compositor advertises no seat", "seat_missing"))
    }

    pub(super) fn output_named(&self, connector: &str) -> Result<WlOutput, AdapterError> {
        self.state
            .outputs
            .iter()
            .find(|(_, name)| name.as_deref() == Some(connector))
            .map(|(output, _)| output.clone())
            .ok_or_else(|| {
                not_available(
                    "The compositor does not name the output of the pointer",
                    "virtual_pointer_output_unsupported",
                )
            })
    }

    /// The proof of the endpoint a held record names: the socket the client
    /// opened, the compositor process that owns it, and the seat.
    pub(super) fn scope(&self, seat: &str) -> Result<HeldScope, AdapterError> {
        let unrecorded =
            || crate::input::held_scope::unrecorded("the compositor process cannot be identified");
        let fd = self
            .connection
            .backend()
            .poll_fd()
            .try_clone_to_owned()
            .map_err(|_| unrecorded())?;
        let owner = endpoint_socket::attested_pid(&fd)
            .and_then(process_facts::peer_instance)
            .ok_or_else(unrecorded)?;
        let endpoint = rustix::net::getpeername(&fd)
            .ok()
            .flatten()
            .and_then(|address| {
                let unix = rustix::net::SocketAddrUnix::try_from(address).ok()?;
                Some(unix.path()?.to_string_lossy().into_owned())
            })
            .ok_or_else(unrecorded)?;
        Ok(HeldScope {
            transport: TRANSPORT.to_owned(),
            endpoint,
            peer: owner,
            seat: seat.to_owned(),
        })
    }
}

#[cfg(test)]
#[path = "virtual_seat_tests.rs"]
mod tests;
