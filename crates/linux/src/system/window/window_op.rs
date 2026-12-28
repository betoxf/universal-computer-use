use crate::system::process::process_instance::same_run;
use std::cell::Cell;
use std::sync::Arc;
use std::time::Duration;

use agent_desktop_core::{
    AdapterError, Deadline, DeliverySemantics, InteractionLease, InteractionPolicy,
    OperationReport, OperationTarget, ProcessIdentity, Rect, WindowInfo, WindowOp,
};
use serde_json::Value;

use super::native_correlation::NativeCorrelation;
use super::surface_read::read_surface;
use super::surface_state::{Owner, SurfaceState};
use super::wayland_toplevels::hint_for;
use super::window_op_hold::{
    PlaceStore, confirm_rectangle, holds_place, is_resize, move_client, remember_place, restore,
    to_client, to_visible, visible_of,
};
pub(in crate::system) use super::window_op_verdict;
use super::window_op_verdict::{
    POLL, POSITION_TOLERANCE, SETTLE_BUDGET, Verdict, ensure_window_capability, judge, locate,
    observed_of, owner_changed, ownership_unverified, requested, unverified, window_readback,
    write_failed,
};
use crate::system::bus::window_id;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::focus::restore_minimized::{Lifted, lift};
use crate::system::process::process_lookup::Lookup;
use crate::system::process::{proc_stat, process_facts};
use crate::system::x11::X11Read;
use crate::system::x11::control::AllowedActions;
use crate::system::x11::control::control_send::{WindowWrite, write_window};
use crate::system::x11::control::window_facts::{WindowFacts, read_facts};
use crate::system::{SharedBus, list_displays};
use crate::tree::{AtspiElement, Extents};

pub(in crate::system) const CONFIRM_PAUSE: Duration = Duration::from_millis(120);
pub(in crate::system) const NUDGE: i32 = 40;

type SurfaceReader<'a> = Box<dyn Fn() -> Result<SurfaceState, AdapterError> + 'a>;

/// What a window operation needs beside its surface reader. `displays` is read
/// live when it is `None`.
pub(in crate::system) struct TxnParts {
    pub(in crate::system) caps: Arc<SessionCapabilities>,
    pub(in crate::system) owner: ProcessIdentity,
    pub(in crate::system) deadline: Deadline,
    pub(in crate::system) places: Option<PlaceStore>,
    pub(in crate::system) displays: Option<Vec<Rect>>,
}

/// One window operation: the session, the process the window was listed
/// under, and the reader of the frame's surface state. Each write is
/// authorized by a surface read taken after the write before it.
pub(in crate::system) struct WindowTxn<'a> {
    pub(in crate::system) caps: Arc<SessionCapabilities>,
    pub(in crate::system) owner: ProcessIdentity,
    pub(in crate::system) deadline: Deadline,
    surface: SurfaceReader<'a>,
    places: Option<PlaceStore>,
    displays: Option<Vec<Rect>>,
    writes: Cell<u32>,
    authorized_after: Cell<Option<u32>>,
}

impl<'a> WindowTxn<'a> {
    pub(in crate::system) fn new(parts: TxnParts, surface: SurfaceReader<'a>) -> Self {
        Self {
            caps: parts.caps,
            owner: parts.owner,
            deadline: parts.deadline,
            surface,
            places: parts.places,
            displays: parts.displays,
            writes: Cell::new(0),
            authorized_after: Cell::new(None),
        }
    }

    fn read(&self) -> Result<SurfaceState, AdapterError> {
        (self.surface)()
    }

    pub(in crate::system) fn facts(&self, client: u32) -> X11Read<WindowFacts> {
        read_facts(&self.caps, client, &self.owner, self.deadline)
    }

    fn allowed(&self, client: u32) -> AllowedActions {
        self.facts(client)
            .ready()
            .map(|facts| facts.allowed)
            .unwrap_or_default()
    }

    fn write(
        &self,
        client: u32,
        write: &WindowWrite,
    ) -> Result<(), crate::system::x11::control::ControlError> {
        write_window(&self.caps, client, write, &self.owner, self.deadline)
    }

    /// Lifts `client` as one write of the operation: it needs the same
    /// authorization as a window write and counts toward the next one.
    pub(in crate::system) fn lift(&self, client: u32) -> Result<Lifted, AdapterError> {
        authorize_write(self, client)?;
        let lifted = lift(&self.caps, client, &self.owner, self.deadline)?;
        self.writes.set(self.writes.get() + 1);
        Ok(lifted)
    }

    pub(in crate::system) fn overview_open(&self) -> Option<bool> {
        crate::system::menu::overview::overview_open()
    }

    pub(in crate::system) fn displays(&self) -> Vec<Rect> {
        if let Some(displays) = &self.displays {
            return displays.clone();
        }
        list_displays(self.deadline)
            .map(|displays| displays.into_iter().map(|display| display.bounds).collect())
            .unwrap_or_default()
    }

    pub(in crate::system) fn remember(
        &self,
        win: &WindowInfo,
        client: u32,
        rectangle: Option<Extents>,
    ) {
        let (Some(store), Some(instance)) = (&self.places, win.process_instance.as_deref()) else {
            return;
        };
        match rectangle {
            Some(place) => {
                let alive = |pid: u32, instance: &str| matches!(process_facts::lookup(pid), Lookup::Found(facts) if same_run(&facts.instance, instance));
                let _ = store.save(client, win.pid.get(), instance, place, &alive);
            }
            None => store.forget(client, instance),
        }
    }

    pub(in crate::system) fn remembered(&self, win: &WindowInfo, client: u32) -> Option<Extents> {
        self.places
            .as_ref()?
            .load(client, win.process_instance.as_deref()?)
    }
}

/// Whether a read taken now still names the stored owner and `client`.
pub(in crate::system) fn ensure_owned_after(
    txn: &WindowTxn,
    client: u32,
) -> Result<(), AdapterError> {
    let state = match txn.read() {
        Ok(state) => state,
        Err(_) => return Err(ownership_unverified()),
    };
    let result = match (&state.owner, &state.correlation) {
        (Owner::Replaced | Owner::Gone, _) => Err(owner_changed()),
        (Owner::Same(_), X11Read::Ready(NativeCorrelation::UniqueBijection(id)))
            if *id == client =>
        {
            Ok(())
        }
        (Owner::Same(_), X11Read::Ready(NativeCorrelation::Incomplete)) => Err(owner_changed()),
        (Owner::Same(_), X11Read::Ready(NativeCorrelation::UniqueBijection(_))) => {
            Err(owner_changed())
        }
        _ => Err(ownership_unverified()),
    };
    if result.is_ok() {
        txn.authorized_after.set(Some(txn.writes.get()));
    }
    result
}

/// A write after the first needs a read taken after the write before it that
/// still names the stored owner and `client`.
fn authorize_write(txn: &WindowTxn, client: u32) -> Result<(), AdapterError> {
    if txn.writes.get() > 0 && txn.authorized_after.get() != Some(txn.writes.get()) {
        ensure_owned_after(txn, client)?;
    }
    Ok(())
}

fn settle(
    txn: &WindowTxn,
    client: u32,
    write: &WindowWrite,
    deadline: Deadline,
) -> (Verdict, Option<WindowFacts>) {
    let limit = deadline.capped(SETTLE_BUDGET);
    loop {
        let mut observed = txn.facts(client).ready();
        let at_limit = limit.is_expired();
        let verdict = match observed {
            Some(facts) => judge(write, &facts, at_limit),
            None if at_limit => Verdict::Mismatch,
            None => Verdict::Pending,
        };
        match verdict {
            Verdict::Satisfied if matches!(write, WindowWrite::MoveResize { .. }) => {
                if limit.remaining() < CONFIRM_PAUSE {
                    return (Verdict::Mismatch, observed);
                }
                let Some(first) = observed else {
                    return (Verdict::Mismatch, None);
                };
                let (stable, latest) = confirm_rectangle(txn, client, first, limit);
                observed = latest;
                match observed {
                    Some(facts) if stable && judge(write, &facts, true) == Verdict::Satisfied => {
                        return (Verdict::Satisfied, Some(facts));
                    }
                    _ if limit.is_expired() => return (Verdict::Mismatch, observed),
                    _ => {}
                }
            }
            Verdict::Pending => {}
            _ => return (verdict, observed),
        }
        std::thread::sleep(POLL.min(limit.remaining()));
    }
}

/// Writes `write` to `client` once `authorize_write` allows it.
pub(in crate::system) fn apply(
    txn: &WindowTxn,
    win: &WindowInfo,
    client: u32,
    write: &WindowWrite,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    authorize_write(txn, client)?;
    if *write == WindowWrite::SetMaximized(true) {
        remember_place(txn, win, client);
    }
    let before = if is_resize(write) {
        txn.facts(client).ready().map(|facts| facts.client)
    } else {
        None
    };
    txn.write(client, write).map_err(write_failed)?;
    txn.writes.set(txn.writes.get() + 1);
    let (verdict, observed) = settle(txn, client, write, deadline);
    ensure_owned_after(txn, client)?;
    let outcome = match verdict {
        Verdict::Satisfied => Ok(()),
        Verdict::Pending | Verdict::Mismatch => {
            let displays = txn.displays();
            Err(unverified(write, observed.as_ref(), &displays))
        }
    };
    if let (Some(place), Some(facts)) = (before, observed)
        && holds_place(&place, &facts.client, &txn.displays())
        && ((facts.client.x - place.x).abs() > POSITION_TOLERANCE
            || (facts.client.y - place.y).abs() > POSITION_TOLERANCE)
    {
        let _ = move_client(txn, win, client, place, deadline);
    }
    outcome.map_err(|error| reobserve(txn, client, error))
}

fn reobserve(txn: &WindowTxn, client: u32, mut error: AdapterError) -> AdapterError {
    let (X11Read::Ready(facts), Some(observed)) = (
        txn.facts(client),
        error
            .details
            .as_mut()
            .and_then(|details| details.get_mut("observed"))
            .filter(|observed| observed.is_object()),
    ) else {
        return error;
    };
    *observed = observed_of(Some(&facts));
    error
}

fn dispatch(
    txn: &WindowTxn,
    win: &WindowInfo,
    op: &WindowOp,
    policy: InteractionPolicy,
    deadline: Deadline,
) -> Result<Option<Value>, AdapterError> {
    let write = requested(op)?;
    if win.process_instance.is_none() {
        return Err(AdapterError::stale_ref_because(
            "A window operation needs the process instance the window was listed with",
        )
        .with_disposition(DeliverySemantics::not_delivered()));
    }
    if proc_stat::is_stopped(win.pid.get()) {
        return Err(AdapterError::app_unresponsive(&win.app)
            .with_disposition(DeliverySemantics::not_delivered()));
    }
    let state = txn
        .read()
        .map_err(|error| error.with_disposition(DeliverySemantics::not_delivered()))?;
    let (client, shadow) = locate(&state, &txn.caps, || hint_for(&txn.caps, win, deadline))?;
    if deadline.is_expired() {
        return Err(deadline
            .timeout_error()
            .with_disposition(DeliverySemantics::not_delivered()));
    }
    if matches!(op, WindowOp::Maximize | WindowOp::Resize { .. }) {
        ensure_window_capability(txn.allowed(client), op)?;
    }
    let done = match write {
        Some(write) => apply(txn, win, client, &to_client(write, shadow), deadline),
        None => restore(txn, win, client, policy, deadline),
    };
    done.map(|()| match op {
        WindowOp::Resize { .. } => txn
            .facts(client)
            .ready()
            .map(|facts| visible_of(observed_of(Some(&facts)), shadow)),
        _ => None,
    })
    .map_err(|error| to_visible(error, shadow))
}

pub(in crate::system) fn run(
    txn: &WindowTxn,
    win: &WindowInfo,
    op: &WindowOp,
    policy: InteractionPolicy,
    deadline: Deadline,
) -> Result<OperationReport, AdapterError> {
    let dispatched = dispatch(txn, win, op, policy, deadline);
    let observed = dispatched.as_ref().ok().cloned().flatten();
    let mut report =
        OperationReport::from_window_dispatch(win, op, window_readback(op), dispatched.map(drop))?;
    if let (Some(observed), Some(Value::Object(details))) =
        (observed, report.result.details.as_mut())
    {
        details.insert("observed".to_owned(), observed);
    }
    Ok(report)
}

pub(crate) fn window_op(
    bus: &SharedBus,
    win: &WindowInfo,
    op: WindowOp,
    policy: InteractionPolicy,
    lease: &InteractionLease,
) -> Result<OperationReport, AdapterError> {
    OperationTarget::for_window(win)?;
    let deadline = lease.deadline();
    let caps = SessionCapabilities::current();
    let (bus_name, path) = window_id::decode(&win.id)
        .map_err(|error| error.with_disposition(DeliverySemantics::not_delivered()))?;
    let frame = AtspiElement::new(bus_name, path, win.pid.get());
    let owner = ProcessIdentity::new(win.pid, win.process_instance.clone().unwrap_or_default());
    let reader_caps = caps.clone();
    let reader_owner = owner.clone();
    let read = move || {
        Ok(
            read_surface(bus, &reader_caps, &frame, Some(&reader_owner), deadline)?
                .map_or_else(SurfaceState::gone, |(_, state)| state),
        )
    };
    let parts = TxnParts {
        caps,
        owner,
        deadline,
        places: PlaceStore::in_runtime_dir(),
        displays: None,
    };
    run(
        &WindowTxn::new(parts, Box::new(read)),
        win,
        &op,
        policy,
        deadline,
    )
}

#[cfg(test)]
#[path = "window_op_tests.rs"]
mod tests;
