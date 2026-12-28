use std::io::ErrorKind;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::time::Duration;

use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, ErrorCode};
use reis::PendingRequestResult;
use reis::ei;
use reis::event::{Device, DeviceCapability, EiEvent, EiEventConverter};
use reis::handshake::EiHandshaker;
use rustix::event::{PollFd, PollFlags};

use std::cell::Cell;
use std::rc::Rc;

use super::eis::{
    Area, CAP_BUTTON, CAP_KEYBOARD, CAP_POINTER, CAP_POINTER_ABSOLUTE, CAP_SCROLL, Emit, LinkEvent,
    resolve,
};
use crate::system::display::endpoint_socket;

const CLIENT_NAME: &str = "agent-desktop";
const HANDSHAKE_SLICE: Duration = Duration::from_millis(100);
const MAX_KEYMAP_BYTES: usize = 1024 * 1024;

/// Why one input was not written: refused before any byte, or the link is lost.
pub(crate) enum Failure {
    Refused(AdapterError),
    Lost(String),
}

impl From<String> for Failure {
    fn from(why: String) -> Self {
        Self::Lost(why)
    }
}

/// The EIS connection of one portal session, spoken through `reis`.
pub(crate) struct ReisLink {
    context: ei::Context,
    converter: EiEventConverter,
    resumed: Vec<Device>,
    emulating: Vec<Device>,
    down: usize,
    sequence: u32,
}

impl ReisLink {
    pub(crate) fn connect(fd: OwnedFd, deadline: Deadline) -> Result<Self, AdapterError> {
        let context = ei::Context::new(UnixStream::from(fd))
            .map_err(|error| failed("the socket cannot be used", error))?;
        let mut handshaker = EiHandshaker::new(CLIENT_NAME, ei::handshake::ContextType::Sender);
        let response = 'handshake: loop {
            let wait = deadline.remaining_slice(HANDSHAKE_SLICE)?;
            if readable(&context, wait).map_err(|error| failed("poll", error))? {
                match read_ready(&context) {
                    Ok(true) => {}
                    Ok(false) => return Err(failed("the handshake ended", "end of stream")),
                    Err(error) => return Err(failed("read", error)),
                }
            }
            while let Some(result) = context.pending_event() {
                let PendingRequestResult::Request(request) = result else {
                    continue;
                };
                if let Some(response) = handshaker
                    .handle_event(request)
                    .map_err(|error| failed("handshake", error))?
                {
                    break 'handshake response;
                }
            }
        };
        let converter = EiEventConverter::new(&context, response);
        Ok(Self {
            context,
            converter,
            resumed: Vec::new(),
            emulating: Vec::new(),
            down: 0,
            sequence: 0,
        })
    }

    fn pump(&mut self, out: &mut Vec<LinkEvent>) -> Result<(), String> {
        while let Some(result) = self.context.pending_event() {
            match result {
                PendingRequestResult::Request(request) => self
                    .converter
                    .handle_event(request)
                    .map_err(|error| error.to_string())?,
                PendingRequestResult::ParseError(error) => return Err(error.to_string()),
                PendingRequestResult::InvalidObject(_) => {}
            }
        }
        while let Some(event) = self.converter.next_event() {
            match event {
                EiEvent::SeatAdded(added) => {
                    added.seat.bind_capabilities(
                        DeviceCapability::Pointer
                            | DeviceCapability::PointerAbsolute
                            | DeviceCapability::Keyboard
                            | DeviceCapability::Button
                            | DeviceCapability::Scroll,
                    );
                    self.context.flush().map_err(|error| error.to_string())?;
                }
                EiEvent::DeviceResumed(resumed) => {
                    out.push(LinkEvent::Resumed(bits_of(&resumed.device)));
                    self.resumed.push(resumed.device);
                }
                EiEvent::DevicePaused(paused) => {
                    let gone = bits_of(&paused.device);
                    self.resumed.retain(|device| *device != paused.device);
                    let lost = gone & !self.resumed_bits();
                    if lost != 0 {
                        out.push(LinkEvent::Paused(lost));
                    }
                }
                EiEvent::DeviceRemoved(removed) => {
                    let gone = bits_of(&removed.device);
                    self.resumed.retain(|device| *device != removed.device);
                    let lost = gone & !self.resumed_bits();
                    if lost != 0 {
                        out.push(LinkEvent::Removed(lost));
                    }
                }
                EiEvent::Disconnected(_) => out.push(LinkEvent::Disconnected),
                _ => {}
            }
        }
        Ok(())
    }

    fn resumed_bits(&self) -> u32 {
        self.resumed
            .iter()
            .fold(0, |bits, device| bits | bits_of(device))
    }

    fn count(&mut self, down: bool) {
        self.down = if down {
            self.down + 1
        } else {
            self.down.saturating_sub(1)
        };
    }

    fn microseconds(&self) -> u64 {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        let ok = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) } == 0;
        if !ok {
            return 0;
        }
        let secs = u64::try_from(ts.tv_sec).unwrap_or(0);
        let nsec = u64::try_from(ts.tv_nsec).unwrap_or(0);
        secs.saturating_mul(1_000_000).saturating_add(nsec / 1_000)
    }

    pub(crate) fn peer_pid(&self) -> Result<u32, std::io::Error> {
        endpoint_socket::attested_pid(&self.context)
            .ok_or_else(|| std::io::Error::other("the input socket names no peer"))
    }

    fn absolute_device_on(&self, target: &Emit) -> Result<(Device, (f32, f32)), Failure> {
        let Emit::Absolute { output, sole, x, y } = target else {
            return Err(Failure::Lost("not an absolute position".to_owned()));
        };
        let mut refusal = None;
        for device in self
            .resumed
            .iter()
            .filter(|device| device.has_capability(DeviceCapability::PointerAbsolute))
        {
            let areas: Vec<Area> = device
                .regions()
                .iter()
                .map(|region| Area {
                    x: region.x,
                    y: region.y,
                    width: region.width,
                    height: region.height,
                    mapping: region.mapping_id.clone(),
                })
                .collect();
            match resolve(&areas, output, *sole, *x, *y) {
                Ok(at) => return Ok((device.clone(), at)),
                Err(error) => refusal = Some(error),
            }
        }
        Err(refusal.map_or_else(
            || Failure::Lost("no resumed device accepts this input".to_owned()),
            Failure::Refused,
        ))
    }

    fn device_for(&self, capability: DeviceCapability) -> Result<Device, String> {
        self.resumed
            .iter()
            .find(|device| device.has_capability(capability))
            .cloned()
            .ok_or_else(|| "no resumed device accepts this input".to_owned())
    }
}

impl ReisLink {
    pub(crate) fn poll(&mut self, wait: Duration) -> Result<Vec<LinkEvent>, String> {
        let mut out = Vec::new();
        if readable(&self.context, wait).map_err(|error| error.to_string())?
            && !read_ready(&self.context).map_err(|error| error.to_string())?
        {
            out.push(LinkEvent::Disconnected);
        }
        self.pump(&mut out)?;
        Ok(out)
    }

    /// Completes an EIS sync round-trip so the server processes all prior frames.
    pub(crate) fn sync(&mut self, deadline: Deadline) -> Result<Vec<LinkEvent>, AdapterError> {
        let done = Rc::new(Cell::new(false));
        let flag = Rc::clone(&done);
        let callback = self.converter.connection().connection().sync(1);
        self.converter
            .add_callback_handler(callback, move |_| flag.set(true));
        self.context
            .flush()
            .map_err(|error| failed("flush", error))?;
        let mut out = Vec::new();
        while !done.get() {
            let wait = deadline.remaining_slice(HANDSHAKE_SLICE)?;
            if readable(&self.context, wait).map_err(|error| failed("poll", error))?
                && !read_ready(&self.context).map_err(|error| failed("read", error))?
            {
                out.push(LinkEvent::Disconnected);
                return Ok(out);
            }
            self.pump(&mut out).map_err(|why| failed("sync", why))?;
            if out.contains(&LinkEvent::Disconnected) {
                return Ok(out);
            }
        }
        Ok(out)
    }

    /// The xkb keymap text of the resumed keyboard device, when it offers one.
    pub(crate) fn keymap(&self) -> Option<String> {
        use std::os::unix::fs::FileExt;
        let device = self
            .resumed
            .iter()
            .find(|device| device.has_capability(DeviceCapability::Keyboard))?;
        let keymap = device.keymap()?;
        if keymap.type_ != ei::keyboard::KeymapType::Xkb {
            return None;
        }
        let size = usize::try_from(keymap.size).ok()?;
        if size == 0 || size > MAX_KEYMAP_BYTES {
            return None;
        }
        let file = std::fs::File::from(keymap.fd.try_clone().ok()?);
        if u64::try_from(size).ok()? > file.metadata().ok()?.len() {
            return None;
        }
        let mut text = vec![0_u8; size];
        file.read_exact_at(&mut text, 0).ok()?;
        let text = String::from_utf8(text).ok()?;
        Some(text.trim_end_matches('\0').to_owned())
    }

    pub(crate) fn emit(&mut self, input: Emit) -> Result<(), Failure> {
        let mut absolute = None;
        let device = match &input {
            Emit::Key { .. } => self.device_for(DeviceCapability::Keyboard),
            Emit::Button { .. } => self.device_for(DeviceCapability::Button),
            Emit::Motion { .. } => self.device_for(DeviceCapability::Pointer),
            Emit::Scroll { .. } => self.device_for(DeviceCapability::Scroll),
            Emit::Await { .. } => return Ok(()),
            Emit::Absolute { .. } => {
                let (device, at) = self.absolute_device_on(&input)?;
                absolute = Some(at);
                Ok(device)
            }
        }
        .map_err(Failure::Lost)?;
        let serial = self.converter.connection().serial();
        if !self.emulating.contains(&device) {
            device.device().start_emulating(serial, self.sequence);
            self.sequence = self.sequence.wrapping_add(1);
            self.emulating.push(device.clone());
        }
        let missing = || "the device lacks the interface".to_owned();
        match input {
            Emit::Await { .. } => {}
            Emit::Key { code, down } => {
                let state = if down {
                    ei::keyboard::KeyState::Press
                } else {
                    ei::keyboard::KeyState::Released
                };
                device
                    .interface::<ei::Keyboard>()
                    .ok_or_else(missing)?
                    .key(code, state);
                self.count(down);
            }
            Emit::Button { code, down } => {
                let state = if down {
                    ei::button::ButtonState::Press
                } else {
                    ei::button::ButtonState::Released
                };
                device
                    .interface::<ei::Button>()
                    .ok_or_else(missing)?
                    .button(code, state);
                self.count(down);
            }
            Emit::Motion { dx, dy } => device
                .interface::<ei::Pointer>()
                .ok_or_else(missing)?
                .motion_relative(dx, dy),
            Emit::Absolute { .. } => {
                let (x, y) = absolute.unwrap_or_default();
                device
                    .interface::<ei::PointerAbsolute>()
                    .ok_or_else(missing)?
                    .motion_absolute(x, y);
            }
            Emit::Scroll { dx, dy } => device
                .interface::<ei::Scroll>()
                .ok_or_else(missing)?
                .scroll(dx, dy),
        }
        device.device().frame(serial, self.microseconds());
        if self.down == 0 {
            for stopped in self.emulating.drain(..) {
                stopped.device().stop_emulating(serial);
            }
        }
        self.context
            .flush()
            .map_err(|error| Failure::Lost(error.to_string()))
    }
}

fn failed(what: &str, detail: impl std::fmt::Display) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        format!("The input connection to the desktop failed: {what}"),
    )
    .with_platform_detail(detail.to_string())
    .with_disposition(DeliverySemantics::not_delivered())
}

fn readable(context: &ei::Context, wait: Duration) -> Result<bool, std::io::Error> {
    let timeout = rustix::event::Timespec {
        tv_sec: i64::try_from(wait.as_secs()).unwrap_or(i64::MAX),
        tv_nsec: i64::from(wait.subsec_nanos()),
    };
    let mut fds = [PollFd::new(context, PollFlags::IN)];
    let ready = rustix::event::poll(&mut fds, Some(&timeout))?;
    Ok(ready > 0)
}

fn read_ready(context: &ei::Context) -> Result<bool, std::io::Error> {
    match context.read() {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::WouldBlock => Ok(true),
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(error),
    }
}

fn bits_of(device: &Device) -> u32 {
    let mut bits = 0;
    if device.has_capability(DeviceCapability::Keyboard) {
        bits |= CAP_KEYBOARD;
    }
    if device.has_capability(DeviceCapability::Pointer) {
        bits |= CAP_POINTER;
    }
    if device.has_capability(DeviceCapability::PointerAbsolute) {
        bits |= CAP_POINTER_ABSOLUTE;
    }
    if device.has_capability(DeviceCapability::Button) {
        bits |= CAP_BUTTON;
    }
    if device.has_capability(DeviceCapability::Scroll) {
        bits |= CAP_SCROLL;
    }
    bits
}
