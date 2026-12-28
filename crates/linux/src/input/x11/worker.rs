use super::xtest_sink::XtestSink;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use agent_desktop_core::{AdapterError, Deadline, ErrorCode};
use serde_json::json;

use super::progress::Progress;
use super::receiver_read::{changed_after, refused_before};
use super::sink_error::SinkError;
use super::verify;
use crate::input::deliver::Delivery;
use crate::input::deliver_phase::{Lifecycle, Phase};
use crate::input::held_journal::HeldJournal;
use crate::input::held_sweep::reported;
use crate::input::keyboard::text_plan::REMAP_RESTORE_HOLD;
use crate::input::plan::Plan;
use crate::input::release_guard::ReleaseGuard;
use crate::input::release_state::ReleaseState;
use crate::input::step::Step;

const PAUSE_SLICE: Duration = Duration::from_millis(10);
pub(super) const ABORT_SUGGESTION: &str = "Run 'snapshot' to read the real state before retrying: some input may already have been delivered";

pub(crate) enum Report {
    Gate,
    Done(Result<Delivery, AdapterError>),
}

pub(crate) struct Link {
    pub(crate) reports: Sender<Report>,
    pub(crate) proceed: Receiver<bool>,
    pub(crate) journal_root: Option<std::path::PathBuf>,
}

/// One command from the caller of a persistent X11 typing stream.
pub(crate) enum StreamRequest {
    Open,
    Plan(Plan),
    Finish { drain: bool },
}

/// One report back to the caller of a persistent X11 typing stream.
pub(crate) enum StreamReply {
    Gate,
    Sent(Result<u32, AdapterError>),
    Done(Result<Delivery, AdapterError>),
}

pub(crate) struct StreamLink {
    pub(crate) requests: Receiver<StreamRequest>,
    pub(crate) replies: Sender<StreamReply>,
    pub(crate) proceed: Receiver<bool>,
    pub(crate) journal_root: Option<std::path::PathBuf>,
}

pub(crate) fn mark_started(error: AdapterError, started: bool) -> AdapterError {
    let mut details = error.details.clone().unwrap_or_else(|| json!({}));
    if let Some(map) = details.as_object_mut() {
        map.insert("physical_delivery_started".into(), started.into());
    }
    error.with_details(details)
}

pub(crate) fn work(
    mut sink: XtestSink,
    plans: Vec<Plan>,
    link: &Link,
    deadline: Deadline,
    progress: &Progress,
) {
    let outcome = reported(execute(&mut sink, &plans, link, deadline, progress));
    let _ = link.reports.send(Report::Done(outcome));
}

pub(crate) fn work_streaming(
    mut sink: XtestSink,
    link: StreamLink,
    deadline: Deadline,
    progress: &Progress,
) {
    let outcome = reported(execute_streaming(&mut sink, &link, deadline, progress));
    let _ = link.replies.send(StreamReply::Done(outcome));
}

fn execute_streaming(
    sink: &mut XtestSink,
    link: &StreamLink,
    deadline: Deadline,
    progress: &Progress,
) -> Result<Delivery, AdapterError> {
    let mut life = Lifecycle::at(Phase::Planned);
    let journal = HeldJournal::open(link.journal_root.as_deref(), sink.scope()?)?;
    let swept = journal.release_stale(sink)?;
    journal.arm()?;
    life.step(Phase::Prepared)?;
    let mut guard = ReleaseGuard::new(sink);
    guard.journal_to(Some(journal));
    loop {
        let request = match recv_request(link, deadline, progress, guard.delivered()) {
            Ok(request) => request,
            Err(error) => return Err(guard.abort(error, ABORT_SUGGESTION)),
        };
        match request {
            StreamRequest::Open => {
                if link.replies.send(StreamReply::Sent(Ok(0))).is_err() {
                    return Err(guard.abort(
                        AdapterError::internal("The typing stream listener left"),
                        ABORT_SUGGESTION,
                    ));
                }
            }
            StreamRequest::Plan(plan) => {
                if let Err(error) = preflight(guard.sink(), std::slice::from_ref(&plan)) {
                    return Err(guard.abort(error, ABORT_SUGGESTION));
                }
                if !stream_gate_passed(link, deadline, progress) {
                    return Err(guard.abort(
                        AdapterError::internal("The input call was stopped between steps"),
                        ABORT_SUGGESTION,
                    ));
                }
                if life.phase() == Phase::Prepared {
                    life.step(Phase::InFlight)?;
                }
                guard.set_origin(plan.release_origin);
                let outcome = hold_receiver(&mut guard, plan.receiver, |guard| {
                    run_plan(guard, &plan, deadline, progress)
                });
                if let Err(error) = outcome {
                    life.step(Phase::UnknownOrPartial)?;
                    life.step(Phase::Releasing)?;
                    life.step(Phase::Finished)?;
                    return Err(guard.abort(error, ABORT_SUGGESTION));
                }
                if link
                    .replies
                    .send(StreamReply::Sent(Ok(guard.delivered())))
                    .is_err()
                {
                    return Err(guard.abort(
                        AdapterError::internal("The typing stream listener left"),
                        ABORT_SUGGESTION,
                    ));
                }
            }
            StreamRequest::Finish { drain } => {
                if drain && guard.has_remaps() {
                    let _ = guard.sink().round_trip();
                    let _ = pause(REMAP_RESTORE_HOLD, deadline, progress, guard.delivered());
                }
                return finish_guard(&mut guard, &mut life, swept, deadline);
            }
        }
    }
}

fn recv_request(
    link: &StreamLink,
    deadline: Deadline,
    progress: &Progress,
    delivered: u32,
) -> Result<StreamRequest, AdapterError> {
    loop {
        check_alive(deadline, progress, delivered)?;
        match link.requests.recv_timeout(PAUSE_SLICE) {
            Ok(request) => return Ok(request),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err(AdapterError::internal(
                    "The typing stream ended before it was finished",
                ));
            }
        }
    }
}

fn stream_gate_passed(link: &StreamLink, deadline: Deadline, progress: &Progress) -> bool {
    if link.replies.send(StreamReply::Gate).is_err() {
        return false;
    }
    while !progress.is_cancelled() && !deadline.is_expired() {
        match link.proceed.recv_timeout(PAUSE_SLICE) {
            Ok(proceed) => return proceed,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return false,
        }
    }
    false
}

fn execute(
    sink: &mut XtestSink,
    plans: &[Plan],
    link: &Link,
    deadline: Deadline,
    progress: &Progress,
) -> Result<Delivery, AdapterError> {
    preflight(sink, plans)?;
    let mut life = Lifecycle::at(Phase::Planned);
    let journal = HeldJournal::open(link.journal_root.as_deref(), sink.scope()?)?;
    let swept = journal.release_stale(sink)?;
    journal.arm()?;
    life.step(Phase::Prepared)?;
    let mut guard = ReleaseGuard::new(sink);
    guard.journal_to(Some(journal));
    for plan in plans {
        if !gate_passed(link) {
            let stopped = AdapterError::internal("The input call was stopped between steps");
            return Err(guard.abort(stopped, ABORT_SUGGESTION));
        }
        if life.phase() == Phase::Prepared {
            life.step(Phase::InFlight)?;
        }
        guard.set_origin(plan.release_origin);
        let outcome = hold_receiver(&mut guard, plan.receiver, |guard| {
            run_plan(guard, plan, deadline, progress)
        });
        if let Err(error) = outcome {
            life.step(Phase::UnknownOrPartial)?;
            life.step(Phase::Releasing)?;
            life.step(Phase::Finished)?;
            return Err(guard.abort(error, ABORT_SUGGESTION));
        }
    }
    finish_guard(&mut guard, &mut life, swept, deadline)
}

fn finish_guard(
    guard: &mut ReleaseGuard<'_>,
    life: &mut Lifecycle,
    swept: bool,
    deadline: Deadline,
) -> Result<Delivery, AdapterError> {
    if life.phase() == Phase::InFlight {
        life.step(Phase::Unverified)?;
        life.step(Phase::Releasing)?;
    }
    if let Err(error) = guard.finish().map_err(SinkError::into_adapter) {
        return Err(guard.abort(error, ABORT_SUGGESTION));
    }
    let touched = guard.touched().clone();
    let delivered = guard.delivered();
    verify::check(guard.sink(), &touched, deadline).map_err(|error| {
        ReleaseState::resumed(delivered, false).enrich_error(error, ABORT_SUGGESTION)
    })?;
    life.step(Phase::Finished)?;
    Ok(Delivery {
        delivered_events: delivered,
        emergency_release_posted: swept,
    })
}

fn hold_receiver(
    guard: &mut ReleaseGuard<'_>,
    receiver: Option<u32>,
    burst: impl FnOnce(&mut ReleaseGuard<'_>) -> Result<(), AdapterError>,
) -> Result<(), AdapterError> {
    let Some(client) = receiver else {
        return burst(guard);
    };
    let before = guard
        .sink()
        .receiver(client)
        .map_err(SinkError::into_adapter)?;
    if !before.holds(client) {
        return Err(refused_before(client, &before));
    }
    burst(guard)?;
    let after = guard
        .sink()
        .receiver(client)
        .map_err(SinkError::into_adapter)?;
    if after.holds(client) {
        Ok(())
    } else {
        Err(changed_after(client, &after))
    }
}

fn gate_passed(link: &Link) -> bool {
    link.reports.send(Report::Gate).is_ok() && link.proceed.recv().unwrap_or(false)
}

fn preflight(sink: &mut XtestSink, plans: &[Plan]) -> Result<(), AdapterError> {
    if !plans
        .iter()
        .flat_map(|plan| &plan.steps)
        .any(|step| matches!(step, Step::MoveTo { .. }))
    {
        return Ok(());
    }
    let (width, height) = sink.root_size().map_err(SinkError::into_adapter)?;
    let (width, height) = (i32::from(width), i32::from(height));
    let outside = |step: &Step| {
        matches!(step, Step::MoveTo { x, y }
            if !(0..width).contains(x) || !(0..height).contains(y))
    };
    if plans.iter().flat_map(|plan| &plan.steps).any(outside) {
        return Err(AdapterError::new(
            ErrorCode::InvalidArgs,
            "A pointer position lies outside the screen",
        )
        .with_details(json!({ "screen_width": width, "screen_height": height }))
        .with_suggestion("Use a point inside the screen bounds")
        .with_disposition(agent_desktop_core::DeliverySemantics::not_delivered()));
    }
    Ok(())
}

fn run_plan(
    guard: &mut ReleaseGuard<'_>,
    plan: &Plan,
    deadline: Deadline,
    progress: &Progress,
) -> Result<(), AdapterError> {
    for step in &plan.steps {
        check_alive(deadline, progress, guard.delivered())?;
        run_step(guard, step, deadline, progress)?;
        progress.record(guard.delivered());
    }
    guard.sink().round_trip().map_err(SinkError::into_adapter)
}

fn run_step(
    guard: &mut ReleaseGuard<'_>,
    step: &Step,
    deadline: Deadline,
    progress: &Progress,
) -> Result<(), AdapterError> {
    if !matches!(step, Step::Pause(_) | Step::CheckTextState) && !progress.begin_dispatch() {
        return Err(deadline.timeout_error().with_details(json!({
            "physical_delivery_started": progress.has_started(),
        })));
    }
    let sent = match step {
        Step::CheckTextState => {
            return guard.sink().ensure_text_state();
        }
        Step::Key { code, down } => guard.key(*code, *down),
        Step::Button { code, down } => guard.button(*code, *down),
        Step::MoveTo { x, y } => guard.move_to(*x, *y),
        Step::Pause(duration) => {
            guard.sink().round_trip().map_err(SinkError::into_adapter)?;
            return pause(*duration, deadline, progress, guard.delivered());
        }
        Step::Keymap(edit) => {
            return guard.edit_keymap(edit).map_err(SinkError::into_adapter);
        }
    };
    sent.map_err(SinkError::into_adapter)
}

fn check_alive(
    deadline: Deadline,
    progress: &Progress,
    delivered: u32,
) -> Result<(), AdapterError> {
    if progress.is_cancelled() || deadline.is_expired() {
        return Err(deadline.timeout_error().with_details(json!({
            "physical_delivery_started": progress.has_started() || delivered > 0,
        })));
    }
    Ok(())
}

fn pause(
    duration: Duration,
    deadline: Deadline,
    progress: &Progress,
    delivered: u32,
) -> Result<(), AdapterError> {
    let mut left = duration;
    while !left.is_zero() {
        check_alive(deadline, progress, delivered)?;
        let slice = left.min(PAUSE_SLICE);
        thread::sleep(slice);
        left = left.saturating_sub(slice);
    }
    Ok(())
}

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "worker_cancel_tests.rs"]
mod cancel_tests;

#[cfg(test)]
#[path = "worker_receiver_tests.rs"]
mod receiver_tests;
