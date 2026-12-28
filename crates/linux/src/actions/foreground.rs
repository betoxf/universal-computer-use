//! What the foreground did during a headless action, read from the front
//! before and after it. A front that could not be read is `Unobservable`.

use std::time::{Duration, Instant};

use agent_desktop_core::{ActionResult, AdapterError, FrontView, InteractionPolicy};
use serde_json::{Value, json};

const SETTLE: Duration = Duration::from_millis(200);
const SETTLE_POLL: Duration = Duration::from_millis(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Foreground {
    NoExplicitActivation,
    ObservedFrontPreserved,
    IntrusionObserved,
    Restored,
    Unobservable,
}

impl Foreground {
    fn name(self) -> &'static str {
        match self {
            Self::NoExplicitActivation => "no_explicit_activation",
            Self::ObservedFrontPreserved => "observed_front_preserved",
            Self::IntrusionObserved => "intrusion_observed",
            Self::Restored => "restored",
            Self::Unobservable => "unobservable",
        }
    }
}

fn front_of(view: &FrontView) -> (Option<&str>, Option<&str>) {
    (
        view.focused.as_ref().map(|window| window.id.as_str()),
        view.top.as_ref().map(|window| window.id.as_str()),
    )
}

pub(crate) fn judge(
    before: Option<&FrontView>,
    after: Option<&FrontView>,
    settled: impl FnOnce() -> Option<FrontView>,
    gave_back: impl FnOnce() -> bool,
) -> Foreground {
    let (Some(before), Some(after)) = (before, after) else {
        return Foreground::Unobservable;
    };
    if front_of(before) != front_of(after) {
        return match settled() {
            Some(view) if front_of(&view) == front_of(before) && gave_back() => {
                Foreground::Restored
            }
            Some(_) => Foreground::IntrusionObserved,
            None => Foreground::Unobservable,
        };
    }
    if gave_back() {
        return Foreground::Restored;
    }
    if after
        .windows
        .iter()
        .all(|window| before.windows.contains(window))
    {
        Foreground::NoExplicitActivation
    } else {
        Foreground::ObservedFrontPreserved
    }
}

fn settle(
    read: &impl Fn() -> Result<FrontView, AdapterError>,
    before: &FrontView,
) -> Option<FrontView> {
    let end = Instant::now() + SETTLE;
    loop {
        let view = read().ok()?;
        if front_of(&view) == front_of(before) || Instant::now() >= end {
            return Some(view);
        }
        std::thread::sleep(SETTLE_POLL);
    }
}

fn note(details: &mut Option<Value>, state: Foreground) {
    if let Some(object) = details.get_or_insert_with(|| json!({})).as_object_mut() {
        object.insert("foreground".into(), json!(state.name()));
    }
}

pub(crate) fn observed(
    policy: InteractionPolicy,
    read: impl Fn() -> Result<FrontView, AdapterError>,
    give_backs: impl Fn() -> u64,
    run: impl FnOnce() -> Result<ActionResult, AdapterError>,
) -> Result<ActionResult, AdapterError> {
    if policy.allow_focus_steal {
        return run();
    }
    let before = read().ok();
    let given_before = give_backs();
    let outcome = run();
    let after = read().ok();
    let state = judge(
        before.as_ref(),
        after.as_ref(),
        || settle(&read, before.as_ref()?),
        || give_backs() > given_before,
    );
    match outcome {
        Ok(mut result) => {
            note(&mut result.details, state);
            Ok(result)
        }
        Err(mut error) => {
            note(&mut error.details, state);
            Err(error)
        }
    }
}

#[cfg(test)]
#[path = "foreground_outcome_tests.rs"]
mod tests;
