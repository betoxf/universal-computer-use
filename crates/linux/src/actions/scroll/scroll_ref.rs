use std::sync::Arc;
use std::time::Instant;

use agent_desktop_core::{
    AdapterError, BoundsSpace, DeliverySemantics, ErrorCode, InteractionLease, NativeHandle, Rect,
    RefEntry, RefGeometry,
};

use super::scroll_bus::BusPort;
use super::scroll_machine::{Reply, Request, Scroller};
use super::scroll_plan::{Axis, BarRange};
use super::scroll_wrap::Orientation;
use crate::system::SharedBus;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::tree::placement::extents::aimable;
use crate::tree::{AtspiElement, Extents, atspi_element};

struct Witness {
    bar: AtspiElement,
    geometry: Geometry,
    range: BarRange,
    bar_bounds: crate::tree::Extents,
    orientation: Orientation,
}

impl Witness {
    fn read(port: &mut BusPort<'_>) -> Option<Self> {
        let geometry = port.geometry().ok()?;
        let BarFound::Found {
            extents: Some(bar_bounds),
        } = port.find_bar(Axis::Vertical).ok()?
        else {
            return None;
        };
        if !uuid_context(port.bar()?.path()) {
            return None;
        }
        Some(Self {
            range: port.range().ok()??,
            bar: port.bar()?.clone(),
            geometry,
            bar_bounds,
            orientation: port.bar_orientation().ok()?,
        })
    }
}

/// GTK4 gives each realized AT-SPI context a random UUID and clears it on
/// unrealize (gtk/a11y/gtkatspicontext.c, gtk_at_spi_context_realize/unrealize).
/// A replacement context therefore cannot inherit this retained object path.
fn uuid_context(path: &str) -> bool {
    let bytes = path.rsplit('/').next().unwrap_or("").as_bytes();
    bytes.len() == 36
        && bytes[14] == b'4'
        && matches!(bytes[19], b'8' | b'9' | b'a' | b'b')
        && bytes.iter().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                *byte == b'_'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

fn usable(witness: &Witness) -> bool {
    [
        witness.geometry.target,
        witness.geometry.container,
        witness.geometry.frame,
        Some(witness.bar_bounds),
    ]
    .into_iter()
    .all(|rect| rect.is_some_and(aimable))
        && witness.range.current >= witness.range.min
        && witness.range.current <= witness.range.max
}

fn translated(entry: &RefEntry, before: &Witness, after: &Witness) -> Option<RefGeometry> {
    let old = entry.geometry.bounds?;
    let first = Rect::from(before.geometry.target?);
    let last = Rect::from(after.geometry.target?);
    let delta = after.range.current - before.range.current;
    if entry.geometry.bounds_space != Some(BoundsSpace::Window)
        || !usable(before)
        || !usable(after)
        || old != first
        || old.width <= 0.0
        || old.height <= 0.0
        || before.bar != after.bar
        || before.orientation != Orientation::Vertical
        || after.orientation != Orientation::Vertical
        || before.bar_bounds != after.bar_bounds
        || before.geometry.container.is_none()
        || before.geometry.frame.is_none()
        || before.geometry.container != after.geometry.container
        || before.geometry.frame != after.geometry.frame
        || before.range.min != after.range.min
        || before.range.max != after.range.max
        || !delta.is_finite()
        || delta.abs() < 0.5
        || first.x != last.x
        || first.width != last.width
        || first.height != last.height
        || (first.y - delta - last.y).abs() >= 1.0
    {
        return None;
    }
    let bounds = Rect {
        y: first.y - delta,
        ..old
    };
    Some(RefGeometry {
        bounds: Some(bounds),
        bounds_hash: bounds.bounds_hash(),
        bounds_space: Some(BoundsSpace::Window),
    })
}

fn eligible(
    entry: &RefEntry,
    element: &AtspiElement,
    toolkit: &crate::tree::properties::toolkit_id::ToolkitId,
) -> bool {
    entry.identity.role == "incrementor"
        && agent_desktop_core::refs::ref_identity::element_token(entry)
            .and_then(crate::tree::element::ancestry::decode)
            .is_some_and(|token| token.names(element))
        && uuid_context(element.path())
        && element
            .scroll_container()
            .is_some_and(|node| uuid_context(node.path()))
        && element
            .frame()
            .is_some_and(|node| uuid_context(node.path()))
        && toolkit
            .name
            .as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case("gtk"))
        && toolkit
            .version
            .as_deref()
            .and_then(|version| version.split('.').next())
            == Some("4")
}

pub(crate) fn scroll(
    session: (&SharedBus, &Arc<SessionCapabilities>),
    entry: &RefEntry,
    handle: &NativeHandle,
    lease: &InteractionLease,
) -> Result<Option<NativeHandle>, AdapterError> {
    let (bus, caps) = session;
    let element = atspi_element(handle)?;
    let mut port = BusPort::new(bus, caps, handle, element, lease.deadline());
    let toolkit = port.toolkit();
    let before = eligible(entry, element, &toolkit)
        .then(|| Witness::read(&mut port))
        .flatten();
    crate::actions::before_pointer(crate::actions::scroll_into_view(bus, caps, handle, lease))?;
    let Some(before) = before else {
        return Ok(None);
    };
    let mut port = BusPort::new(bus, caps, handle, element, lease.deadline());
    let Some(after) = Witness::read(&mut port) else {
        return Ok(None);
    };
    let Some(geometry) = translated(entry, &before, &after) else {
        return Ok(None);
    };
    let mut moved = entry.clone();
    moved.geometry = geometry;
    let Ok(resolved) = crate::tree::resolve_element_strict(bus, &moved, lease.deadline()) else {
        return Ok(None);
    };
    let live = atspi_element(&resolved)?;
    if live != element
        || live.frame() != element.frame()
        || live.scroll_container() != element.scroll_container()
    {
        return Err(AdapterError::stale_ref_because(
            "the scroll target's ancestry changed",
        ));
    }
    Ok(Some(resolved))
}

/// What the target reads as before anything is tried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct View {
    pub(crate) offscreen: Option<bool>,
    pub(crate) hidden: bool,
    pub(crate) window_minimized: bool,
    pub(crate) bounds_provable: bool,
}

/// Where the target, its scroll container and its window are, in window
/// coordinates, and the nearest sibling that is showing (places apart and
/// rectangle) for a target without a position of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Geometry {
    pub(crate) target: Option<Extents>,
    pub(crate) container: Option<Extents>,
    pub(crate) frame: Option<Extents>,
    pub(crate) neighbour: Option<(i64, Extents)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BarFound {
    Found { extents: Option<Extents> },
    Missing { container: bool },
}

fn perform(port: &mut BusPort<'_>, request: Request) -> Result<Reply, AdapterError> {
    match request {
        Request::View => port.view().map(Reply::View),
        Request::Toolkit => Ok(Reply::Toolkit(port.toolkit())),
        Request::Geometry => port.geometry().map(Reply::Geometry),
        Request::Observe => port.observe().map(Reply::Observed),
        Request::ScrollTo => port.scroll_to().map(Reply::Scrolled),
        Request::FindBar(axis) => port.find_bar(axis).map(Reply::Bar),
        Request::Range => port.range().map(Reply::Range),
        Request::Write(value) => port.write(value).map(|()| Reply::Written),
        Request::Pause(span) => {
            std::thread::sleep(span.min(port.deadline.remaining()));
            Ok(Reply::Paused)
        }
        Request::Done(_) => Err(AdapterError::internal("a finished scroll was performed")),
    }
}

/// Brings the target on screen by the rungs its toolkit answers to, judging
/// each by looking at the target again and never by what a call returned. An
/// element already on screen, or one whose position a pointer could not use,
/// is left alone.
pub(crate) fn scroll_into_view(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    handle: &NativeHandle,
    lease: &InteractionLease,
) -> Result<bool, AdapterError> {
    let deadline = lease.deadline();
    let element = atspi_element(handle)?;
    let mut port = BusPort::new(bus, caps, handle, element, deadline);
    let began = Instant::now();
    let mut machine = Scroller::new(deadline.remaining());
    let mut reply = Reply::Start;
    loop {
        match machine.step(reply, began.elapsed()) {
            Request::Done(done) => return done,
            request => {
                reply = perform(&mut port, request).unwrap_or_else(Reply::Failed);
            }
        }
    }
}

/// What the pointer path makes of a scroll it ran before its first pointer
/// event. A failed scroll leaves the gesture undelivered whatever the scroll
/// itself delivered. A toolkit that recycles the target's row while the list
/// moves leaves a stale handle for an element that lives on, so a handle that
/// went stale after the scroll was delivered ends the scroll and the caller
/// resolves its ref again to look.
pub(crate) fn before_pointer(scroll: Result<bool, AdapterError>) -> Result<(), AdapterError> {
    match scroll {
        Ok(_) => Ok(()),
        Err(error)
            if error.code == ErrorCode::StaleRef
                && error.disposition == DeliverySemantics::uncertain() =>
        {
            Ok(())
        }
        Err(error) => Err(error.with_disposition(DeliverySemantics::not_delivered())),
    }
}

#[cfg(test)]
#[path = "scroll_ref_tests.rs"]
mod scroll_ref_tests;
