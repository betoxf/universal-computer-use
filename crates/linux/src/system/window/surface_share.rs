use std::cell::RefCell;
use std::sync::Arc;

use agent_desktop_core::{AdapterError, Deadline};

use super::surface_read::read_surface;
use super::surface_state::SurfaceState;
use crate::system::SharedBus;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::registry::listed_window::ListedWindow;
use crate::system::x11::stacking::stacking_scope;
use crate::tree::AtspiElement;
use crate::tree::placement::transform::SurfaceEpoch;

type Read = Option<(ListedWindow, SurfaceState)>;
type FrameKey = (String, String, u32);

struct Shared {
    frame: FrameKey,
    read: Read,
}

type Aimed = Option<SurfaceEpoch>;

thread_local! {
    static SCOPE: RefCell<Option<Option<Shared>>> = const { RefCell::new(None) };
    static AIMED: RefCell<Aimed> = const { RefCell::new(None) };
}

/// One use of a frame's surface that reads it once: every read of the same
/// frame while the scope is open sees the first one, and the scope ends when
/// the value is dropped. Outside a scope every read is fresh, and a second
/// command never sees what the first one read.
pub(crate) struct SurfaceScope {
    owns: bool,
}

impl SurfaceScope {
    pub(crate) fn open() -> Self {
        let owns = SCOPE.with(|scope| {
            let mut scope = scope.borrow_mut();
            let free = scope.is_none();
            if free {
                *scope = Some(None);
                stacking_scope::begin();
            }
            free
        });
        Self { owns }
    }
}

impl Drop for SurfaceScope {
    fn drop(&mut self) {
        if self.owns {
            SCOPE.with(|scope| *scope.borrow_mut() = None);
            stacking_scope::end();
            AIMED.with(|aimed| *aimed.borrow_mut() = None);
        }
    }
}

/// Forgets what the open scope read, because a write to the windows is about
/// to change it.
pub(crate) fn forget_shared() {
    stacking_scope::forget();
    SCOPE.with(|scope| {
        if let Some(slot) = scope.borrow_mut().as_mut() {
            *slot = None;
        }
    });
}

/// The first calibrated epoch a scope reads is the one its point is aimed
/// through. Every later read of the command must agree with it.
fn note_aimed(read: &Read) {
    let Some((_, state)) = read else {
        return;
    };
    let Some(calibration) = state.transform().calibration().copied() else {
        return;
    };
    let open = SCOPE.with(|scope| scope.borrow().is_some());
    if open {
        AIMED.with(|aimed| {
            aimed.borrow_mut().get_or_insert(calibration.epoch());
        });
    }
}

/// The epoch the open scope aimed through, if it read one.
pub(crate) fn aimed_epoch() -> Option<SurfaceEpoch> {
    AIMED.with(|aimed| *aimed.borrow())
}

/// Sets the epoch the command's point was certified through, so every later
/// check of the same command compares against it however the scope's reads
/// were dropped in between. `None` certifies nothing and clears the pin.
pub(crate) fn pin_aimed(epoch: Option<SurfaceEpoch>) {
    AIMED.with(|aimed| *aimed.borrow_mut() = epoch);
}

fn through(
    wanted: FrameKey,
    fresh: impl FnOnce() -> Result<Read, AdapterError>,
) -> Result<Read, AdapterError> {
    let shared = SCOPE.with(|scope| {
        scope
            .borrow()
            .as_ref()
            .and_then(|slot| slot.as_ref())
            .filter(|shared| shared.frame == wanted)
            .map(|shared| shared.read.clone())
    });
    if let Some(read) = shared {
        return Ok(read);
    }
    let read = fresh()?;
    note_aimed(&read);
    SCOPE.with(|scope| {
        if let Some(slot) = scope.borrow_mut().as_mut() {
            *slot = Some(Shared {
                frame: wanted,
                read: read.clone(),
            });
        }
    });
    Ok(read)
}

/// Hands the open scope a read taken elsewhere after the last write, so the
/// reads that follow it in the same command are answered by it. With no
/// scope open it does nothing.
pub(crate) fn remember_surface(frame: &AtspiElement, read: Read) {
    let key = (
        frame.bus_name().to_owned(),
        frame.path().to_owned(),
        frame.pid(),
    );
    note_aimed(&read);
    SCOPE.with(|scope| {
        if let Some(slot) = scope.borrow_mut().as_mut() {
            *slot = Some(Shared { frame: key, read });
        }
    });
}

/// `read_surface` for a use that shares the read its scope already made of
/// the same frame. With no scope open it is a fresh read.
pub(crate) fn read_surface_shared(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    frame: &AtspiElement,
    deadline: Deadline,
) -> Result<Read, AdapterError> {
    let key = (
        frame.bus_name().to_owned(),
        frame.path().to_owned(),
        frame.pid(),
    );
    through(key, || read_surface(bus, caps, frame, None, deadline))
}

#[cfg(test)]
#[path = "surface_share_tests.rs"]
mod tests;
