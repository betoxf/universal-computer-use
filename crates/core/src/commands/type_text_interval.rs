//! `type --interval-ms`: types text one keystroke unit at a time on a steady
//! clock, inside one command. The first unit is a full ref action: strict
//! resolution, actionability, cursor travel and verification, and a headed one
//! also focuses the target's window. The burst then keeps that element for the
//! remaining units and takes the interaction lease only while each unit is
//! delivered, so other callers act between keystrokes and per-keystroke
//! resolution cannot make the rhythm uneven. Each unit re-runs the live identity
//! check under that lease. Each unit still goes through the
//! adapter's own delivery checks, which for physical keystrokes confirm that the
//! target's process and focused element are unchanged before a key is posted.
//! The result is verified against the field as the last keystroke left it, and
//! a `--wait-for` condition is waited on once, after the last keystroke.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::{
    AdapterError, AppError, DeliverySemantics,
    actions::action::Action,
    adapter::PlatformAdapter,
    commands::helpers::{RefArgs, execute_ref_action_landing},
    commands::type_text::{TypeArgs, default_timeout_ms},
    context::CommandContext,
};

pub(crate) use crate::typing::keystroke_units;

pub(crate) fn execute(
    args: TypeArgs,
    interval_ms: u64,
    adapter: &dyn PlatformAdapter,
    context: &CommandContext,
) -> Result<Value, AppError> {
    crate::commands::helpers::validate_post_action_wait(context)?;
    let per_keystroke = context.clone().with_wait_selector(None);
    let units = keystroke_units(&args.text);
    let mut clock = Clock {
        interval: Duration::from_millis(interval_ms),
        due: None,
    };
    let waits = args.timeout_ms != Some(0);
    let budget = |unit: &str| {
        args.timeout_ms
            .filter(|timeout_ms| *timeout_ms > 0)
            .unwrap_or_else(|| default_timeout_ms(unit))
    };
    let mut last = Value::Null;
    let mut burst: Option<Burst> = None;
    for (index, unit) in units.iter().enumerate() {
        let slot = clock.wait();
        let request = context
            .request_base(Action::TypeText(unit.clone()))
            .with_typing_mode(crate::actions::TypingMode::FixedIntervalUnit);
        let mut landed = None;
        let delivered = match &burst {
            Some(burst) => deliver(adapter, burst, request, budget(unit)).map(|_| {
                crate::ref_action::presentation::move_caret(
                    adapter,
                    context,
                    &burst.handle,
                    burst.entry.process.pid,
                );
            }),
            None => execute_ref_action_landing(
                RefArgs {
                    ref_id: args.ref_id.clone(),
                    timeout_ms: waits.then(|| budget(unit)),
                },
                adapter,
                request,
                &per_keystroke,
            )
            .map(|(value, handle, entry)| {
                last = value;
                landed = Some((handle, entry));
            }),
        };
        delivered.map_err(|error| after_partial_delivery(error, index, units.len()))?;
        clock.delivered(slot);
        if let Some((handle, entry)) = landed {
            burst = Some(burst_around(handle, entry));
        }
    }
    let Some(burst) = burst else {
        return Ok(with_keystrokes(last, units.len(), interval_ms));
    };
    if units.len() > 1 {
        let expected = expected_final_value(&last, &units);
        super::type_text_interval_verify::verify_burst(
            &mut last,
            adapter,
            &burst.handle,
            expected.as_deref(),
        );
    }
    let value = with_keystrokes(last, units.len(), interval_ms);
    if context.wait_selector().is_none() {
        return Ok(value);
    }
    crate::commands::helpers::apply_post_action_wait(value, Some(&burst.entry), adapter, context)
}

/// What the field should read once every keystroke has landed, when the first
/// keystroke's readback shows it was typed at the end of the field: that value
/// with the rest of the text after it. `None` when the field was not readable
/// or the text went in part way through it.
fn expected_final_value(first: &Value, units: &[String]) -> Option<String> {
    let after_first = first.pointer("/post_state/value")?.as_str()?;
    after_first
        .ends_with(units.first()?.as_str())
        .then(|| format!("{after_first}{}", units[1..].concat()))
}

/// Spaces keystrokes an interval apart. The grid slides rather than catching
/// up: a keystroke that is slow to land, or waits for the interaction lease,
/// pushes the rest back instead of letting them go out in a rush.
struct Clock {
    interval: Duration,
    due: Option<Instant>,
}

impl Clock {
    /// Waits until the next keystroke is due, and returns the slot it goes
    /// out in. The first keystroke goes at once.
    fn wait(&mut self) -> Instant {
        let Some(due) = self.due else {
            return crate::wait::deadline::now();
        };
        if let Some(wait) = due.checked_duration_since(crate::wait::deadline::now()) {
            crate::wait::deadline::sleep(wait);
        }
        due
    }

    /// Schedules the next keystroke once the one sent in `slot` has landed.
    fn delivered(&mut self, slot: Instant) {
        self.due = Some(next_due(slot, crate::wait::deadline::now(), self.interval));
    }
}

/// When the keystroke after the one sent in `slot` is due, given that it
/// landed at `now`: an interval after its slot, or half an interval after it
/// landed when it landed late, so two keystrokes never land a frame apart.
fn next_due(slot: Instant, now: Instant, interval: Duration) -> Instant {
    (slot + interval).max(now + interval / 2)
}

/// The saved ref, its resolved element and process instance, which every later
/// keystroke must still reach.
struct Burst {
    entry: crate::RefEntry,
    handle: crate::NativeHandle,
    process: Option<crate::ProcessIdentity>,
}

fn burst_around(handle: crate::NativeHandle, entry: crate::RefEntry) -> Burst {
    let process = entry
        .process
        .process_instance
        .as_deref()
        .filter(|instance| !instance.is_empty())
        .map(|instance| crate::ProcessIdentity::new(entry.process.pid, instance));
    Burst {
        entry,
        handle,
        process,
    }
}

fn deliver(
    adapter: &dyn PlatformAdapter,
    burst: &Burst,
    request: crate::ActionRequest,
    timeout_ms: u64,
) -> Result<crate::ActionResult, AppError> {
    let pid = burst.process.as_ref().map(|process| process.pid);
    let real_input = request.policy.allow_focus_steal || request.policy.allow_cursor_move;
    let deadline = crate::Deadline::after(timeout_ms)?;
    let scope = crate::InteractionLeaseScope::for_input(real_input, None, pid);
    let lease = adapter.acquire_scoped_interaction_lease(scope, deadline)?;
    confirm_target(adapter, burst, &request, deadline)?;
    let request = match &burst.process {
        Some(process) => request.with_expected_process(process.clone()),
        None => request,
    };
    Ok(adapter.execute_action(&burst.handle, request, &lease)?)
}

/// Re-runs the first keystroke's live check so a replacement element is refused.
fn confirm_target(
    adapter: &dyn PlatformAdapter,
    burst: &Burst,
    request: &crate::ActionRequest,
    deadline: crate::Deadline,
) -> Result<(), AppError> {
    crate::actionability::check_live_with_stability(
        &crate::actionability::LiveCheckTarget {
            entry: &burst.entry,
            handle: &burst.handle,
            adapter,
            deadline,
        },
        request,
        crate::actionability::StabilityExpectation::permissive(burst.entry.geometry.bounds_hash),
    )?;
    Ok(())
}

fn after_partial_delivery(error: AppError, typed: usize, total: usize) -> AppError {
    if typed == 0 {
        return error;
    }
    let adapter_error = match error {
        AppError::Adapter(error) => error,
        other => AdapterError::internal(other.to_string()),
    };
    let mut details = adapter_error.details.clone().unwrap_or_else(|| json!({}));
    if let Some(object) = details.as_object_mut() {
        object.insert("typed_keystrokes".into(), json!(typed));
        object.insert("keystrokes".into(), json!(total));
    }
    AppError::Adapter(
        adapter_error
            .with_details(details)
            .with_disposition(DeliverySemantics::delivered_unverified()),
    )
}

fn with_keystrokes(mut value: Value, keystrokes: usize, interval_ms: u64) -> Value {
    if let Some(object) = value.as_object_mut() {
        object.insert("keystrokes".into(), json!(keystrokes));
        object.insert("interval_ms".into(), json!(interval_ms));
    }
    value
}

#[cfg(test)]
#[path = "type_text_interval_tests.rs"]
mod tests;
