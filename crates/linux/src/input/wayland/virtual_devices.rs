//! The virtual keyboard and virtual pointer of a wlroots-family compositor as
//! a `WaylandSink`. The keysym edges the driver sends go through the embedded
//! keymap to evdev keys; a modifier keysym is modifier state and sends no key.
//! Pointer events are framed one by one, so a `Frame` edge adds nothing.

use std::io::Write;
use std::os::fd::AsFd;
use std::time::Instant;

use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics};
use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, memfd_create};
use wayland_client::delegate_noop;
use wayland_client::protocol::wl_pointer::{Axis, AxisSource, ButtonState};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1;
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1;

use super::layout::outside_layout_error;
use super::sink::{Edge, Emitted, SinkNeed, WaylandSink};
use super::virtual_keymap::{KEYMAP_TEXT, modifier_of, stroke_for_keysym};
use super::virtual_seat::{Link, State, not_available, transport_failure};
use crate::input::held_scope::HeldScope;

const KEYMAP_FORMAT_XKB_V1: u32 = 1;
const POINTER_MANAGER_VERSIONS: std::ops::RangeInclusive<u32> = 1..=2;
const POINTER_MANAGER_WITH_OUTPUT: u32 = 2;
const PIXELS_PER_WHEEL_STEP: f64 = 15.0;

delegate_noop!(State: ZwpVirtualKeyboardManagerV1);
delegate_noop!(State: ZwpVirtualKeyboardV1);
delegate_noop!(State: ZwlrVirtualPointerManagerV1);
delegate_noop!(State: ZwlrVirtualPointerV1);

struct Pointer {
    device: ZwlrVirtualPointerV1,
    output: String,
    width: u32,
    height: u32,
}

#[derive(Default)]
pub(crate) struct VirtualDevices {
    link: Option<Link>,
    keyboard: Option<ZwpVirtualKeyboardV1>,
    pointer: Option<Pointer>,
    held_modifiers: u32,
    sent_modifiers: u32,
    started: Option<Instant>,
}

fn before_delivery(mut error: AdapterError) -> AdapterError {
    error.details.get_or_insert_with(|| serde_json::json!({}))["physical_delivery_started"] =
        false.into();
    error.with_disposition(DeliverySemantics::not_delivered())
}

impl VirtualDevices {
    fn open_devices(
        &mut self,
        need: &SinkNeed,
        deadline: Deadline,
    ) -> Result<HeldScope, AdapterError> {
        self.link = Some(Link::connect(deadline)?);
        self.started = Some(Instant::now());
        let (_, seat) = self.link()?.seat()?;
        if need.keyboard {
            self.create_keyboard(deadline)?;
        }
        if let Some(output) = &need.pointer_output {
            self.create_pointer(output, deadline)?;
        }
        self.link()?.scope(&seat)
    }

    fn link(&mut self) -> Result<&mut Link, AdapterError> {
        self.link
            .as_mut()
            .ok_or_else(|| AdapterError::internal("The virtual devices were not opened"))
    }

    fn now(&self) -> u32 {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        let ok = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) } == 0;
        if !ok {
            return 0;
        }
        let ms = (ts.tv_sec as u64).wrapping_mul(1_000) + (ts.tv_nsec as u64 / 1_000_000);
        ms as u32
    }

    fn create_keyboard(&mut self, deadline: Deadline) -> Result<(), AdapterError> {
        let link = self.link()?;
        let (seat, _) = link.seat()?;
        let qh = link.handle();
        let manager: ZwpVirtualKeyboardManagerV1 = link.bind(1..=1).ok_or_else(|| {
            not_available(
                "The compositor does not advertise a virtual keyboard",
                "virtual_keyboard_unavailable",
            )
        })?;
        let device = manager.create_virtual_keyboard(&seat, &qh, ());
        let mut bytes = KEYMAP_TEXT.as_bytes().to_vec();
        bytes.push(0);
        let fd = memfd_create(
            "agent-desktop-keymap",
            MemfdFlags::ALLOW_SEALING | MemfdFlags::CLOEXEC,
        )
        .map_err(|error| transport_failure("The keymap file cannot be created", error))?;
        let mut file = std::fs::File::from(fd);
        file.write_all(&bytes)
            .map_err(|error| transport_failure("The keymap file cannot be written", error))?;
        fcntl_add_seals(
            &file,
            SealFlags::SHRINK | SealFlags::GROW | SealFlags::WRITE,
        )
        .map_err(|error| transport_failure("The keymap file cannot be sealed", error))?;
        device.keymap(KEYMAP_FORMAT_XKB_V1, file.as_fd(), bytes.len() as u32);
        self.keyboard = Some(device);
        self.link()?.roundtrip(deadline)
    }

    fn create_pointer(&mut self, connector: &str, deadline: Deadline) -> Result<(), AdapterError> {
        let extent = crate::system::list_displays(deadline)?
            .into_iter()
            .find(|display| display.id.split('+').next() == Some(connector))
            .map(|display| (display.bounds.width, display.bounds.height))
            .filter(|(width, height)| *width >= 1.0 && *height >= 1.0)
            .ok_or_else(|| {
                not_available(
                    "The output of the pointer has no readable size",
                    "virtual_pointer_output_unsupported",
                )
            })?;
        let link = self.link()?;
        let (seat, _) = link.seat()?;
        let output = link.output_named(connector)?;
        let qh = link.handle();
        let manager: ZwlrVirtualPointerManagerV1 =
            link.bind(POINTER_MANAGER_VERSIONS).ok_or_else(|| {
                not_available(
                    "The compositor does not advertise a virtual pointer",
                    "virtual_pointer_unavailable",
                )
            })?;
        if wayland_client::Proxy::version(&manager) < POINTER_MANAGER_WITH_OUTPUT {
            return Err(not_available(
                "The virtual pointer cannot be bound to an output",
                "virtual_pointer_output_unsupported",
            ));
        }
        let device =
            manager.create_virtual_pointer_with_output(Some(&seat), Some(&output), &qh, ());
        self.pointer = Some(Pointer {
            device,
            output: connector.to_owned(),
            width: extent.0 as u32,
            height: extent.1 as u32,
        });
        self.link()?.roundtrip(deadline)
    }

    fn set_modifiers(&mut self, mask: u32) -> bool {
        if mask == self.sent_modifiers {
            return false;
        }
        let Some(keyboard) = &self.keyboard else {
            return false;
        };
        keyboard.modifiers(mask, 0, 0, 0);
        self.sent_modifiers = mask;
        true
    }

    /// Writes a key edge. The answer says whether a request went out: a
    /// modifier release that changes nothing writes none.
    fn key(&mut self, keysym: u32, down: bool, deadline: Deadline) -> Result<bool, AdapterError> {
        if self.keyboard.is_none() {
            self.create_keyboard(deadline)?;
        }
        if let Some(modifier) = modifier_of(keysym) {
            self.held_modifiers = if down {
                self.held_modifiers | modifier.0
            } else {
                self.held_modifiers & !modifier.0
            };
            return Ok(self.set_modifiers(self.held_modifiers));
        }
        let stroke = stroke_for_keysym(keysym).ok_or_else(outside_layout_error)?;
        let time = self.now();
        if down {
            self.set_modifiers(self.held_modifiers | stroke.modifiers.0);
        }
        let device = self.keyboard.as_ref().ok_or_else(|| {
            not_available(
                "No virtual keyboard is open",
                "virtual_keyboard_unavailable",
            )
        })?;
        device.key(time, stroke.code, u32::from(down));
        if !down {
            self.set_modifiers(self.held_modifiers);
        }
        Ok(true)
    }

    /// The pointer a button or relative edge needs. A release of what a dead
    /// call left held can arrive on a call that opened only a keyboard, so a
    /// pointer with no output is created then.
    fn pointer(&mut self, deadline: Deadline) -> Result<&Pointer, AdapterError> {
        if self.pointer.is_none() {
            self.create_plain_pointer(deadline)?;
        }
        self.pointer.as_ref().ok_or_else(|| {
            not_available("No virtual pointer is open", "virtual_pointer_unavailable")
        })
    }

    fn create_plain_pointer(&mut self, deadline: Deadline) -> Result<(), AdapterError> {
        let link = self.link()?;
        let (seat, _) = link.seat()?;
        let qh = link.handle();
        let manager: ZwlrVirtualPointerManagerV1 =
            link.bind(POINTER_MANAGER_VERSIONS).ok_or_else(|| {
                not_available(
                    "The compositor does not advertise a virtual pointer",
                    "virtual_pointer_unavailable",
                )
            })?;
        let device = manager.create_virtual_pointer(Some(&seat), &qh, ());
        self.pointer = Some(Pointer {
            device,
            output: String::new(),
            width: 0,
            height: 0,
        });
        self.link()?.roundtrip(deadline)
    }

    fn edge(&mut self, edge: &Edge, deadline: Deadline) -> Result<bool, AdapterError> {
        let time = self.now();
        match edge {
            Edge::Key { keysym, down } => self.key(*keysym, *down, deadline),
            Edge::Button { code, down } => {
                let pointer = self.pointer(deadline)?;
                let state = if *down {
                    ButtonState::Pressed
                } else {
                    ButtonState::Released
                };
                pointer.device.button(time, *code, state);
                pointer.device.frame();
                Ok(true)
            }
            Edge::MotionAbsolute { output, x, y } => {
                let pointer = self.pointer(deadline)?;
                let inside = *output == pointer.output
                    && *x >= 0.0
                    && *y >= 0.0
                    && *x < f64::from(pointer.width)
                    && *y < f64::from(pointer.height);
                if !inside {
                    return Err(not_available(
                        "The point lies outside the output extent",
                        "point_outside_output",
                    ));
                }
                pointer.device.motion_absolute(
                    time,
                    *x as u32,
                    *y as u32,
                    pointer.width,
                    pointer.height,
                );
                pointer.device.frame();
                Ok(true)
            }
            Edge::MotionRelative { dx, dy } => {
                let pointer = self.pointer(deadline)?;
                pointer.device.motion(time, *dx, *dy);
                pointer.device.frame();
                Ok(true)
            }
            Edge::Axis { dx, dy } => {
                let pointer = self.pointer(deadline)?;
                pointer.device.axis_source(AxisSource::Wheel);
                for (axis, steps) in [
                    (Axis::HorizontalScroll, dx.round() as i32),
                    (Axis::VerticalScroll, dy.round() as i32),
                ] {
                    if steps != 0 {
                        pointer.device.axis_discrete(
                            time,
                            axis,
                            f64::from(steps) * PIXELS_PER_WHEEL_STEP,
                            steps,
                        );
                    }
                }
                pointer.device.frame();
                Ok(true)
            }
            Edge::Frame | Edge::Sync => Ok(false),
        }
    }
}

impl WaylandSink for VirtualDevices {
    fn open(&mut self, need: &SinkNeed, deadline: Deadline) -> Result<HeldScope, AdapterError> {
        self.open_devices(need, deadline).map_err(before_delivery)
    }

    fn emit(&mut self, batch: &[Edge], deadline: Deadline) -> Result<Emitted, AdapterError> {
        let mut wrote = false;
        for edge in batch {
            wrote |= self.edge(edge, deadline)?;
        }
        let roundtrip = batch.contains(&Edge::Sync);
        let link = self.link()?;
        if roundtrip {
            link.roundtrip(deadline)?;
        } else {
            link.flush()?;
        }
        Ok(if wrote {
            Emitted::Sent
        } else {
            Emitted::AlreadyClear
        })
    }

    fn finish(&mut self, _keep: bool, deadline: Deadline) -> Result<(), AdapterError> {
        self.set_modifiers(0);
        let confirmed = self
            .link
            .as_mut()
            .map_or(Ok(()), |link| link.roundtrip(deadline));
        if let Some(keyboard) = self.keyboard.take() {
            keyboard.destroy();
        }
        if let Some(pointer) = self.pointer.take() {
            pointer.device.destroy();
        }
        if let Some(link) = self.link.take() {
            let _ = link.connection.flush();
        }
        confirmed
    }
}

#[cfg(test)]
#[path = "virtual_devices_tests.rs"]
mod tests;
