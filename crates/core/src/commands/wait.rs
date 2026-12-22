use crate::{
    AppError, ErrorCode,
    adapter::{PlatformAdapter, WindowFilter},
    commands::{
        wait_app_surface::{AppScope, wait_for_menu, wait_for_surface},
        wait_element::{ElementWaitInput, wait_for_element},
        wait_mode::WaitMode,
        wait_notification,
        wait_poll::{self, PollOutcome},
        wait_surface::SurfaceWait,
        wait_text_match, wait_timeout,
    },
    context::CommandContext,
    refs::refs_store::RefStore,
    snapshot::{self, emit_snapshot_saved},
    trace::trace_artifacts,
    tree::search_text,
};
use serde_json::{Value, json};
use std::cell::Cell;
use std::time::Instant;

#[derive(Clone)]
pub struct WaitArgs {
    pub mode: WaitModeArgs,
    pub predicate: WaitPredicateArgs,
    pub timeout_ms: u64,
    pub app: Option<String>,
}

#[derive(Clone, Default)]
pub struct WaitModeArgs {
    pub ms: Option<u64>,
    pub element: Option<String>,
    pub window: Option<String>,
    pub text: Option<String>,
    pub surface: Option<SurfaceWait>,
    pub event: Option<String>,
    pub window_id: Option<String>,
}

#[derive(Clone)]
pub struct WaitPredicateArgs {
    pub predicate: Option<String>,
    pub value: Option<String>,
    pub action: Option<String>,
    pub count: Option<usize>,
}

pub fn execute(
    args: WaitArgs,
    adapter: &dyn PlatformAdapter,
    context: &CommandContext,
) -> Result<Value, AppError> {
    let timeout_ms = args.timeout_ms;
    match WaitMode::from_args(args)? {
        WaitMode::Sleep(ms) => {
            let deadline = crate::Deadline::after(ms)?;
            std::thread::sleep(deadline.remaining());
            if deadline.was_capped() {
                return Err(deadline.timeout_error().into());
            }
            Ok(json!({ "waited_ms": ms }))
        }
        WaitMode::Menu {
            app,
            window_id,
            open,
        } => wait_for_menu(AppScope { app, window_id }, open, timeout_ms, adapter),
        WaitMode::Surface {
            app,
            window_id,
            kind,
        } => wait_for_surface(AppScope { app, window_id }, kind, timeout_ms, adapter),
        WaitMode::Notification { app, text } => {
            wait_notification::wait_for_notification(app, text, timeout_ms, adapter, context)
        }
        WaitMode::Element { ref_id, predicate } => wait_for_element(
            ElementWaitInput {
                ref_id,
                predicate,
                timeout_ms,
            },
            adapter,
            context,
        ),
        WaitMode::Window { title, app } => wait_for_window(title, app, timeout_ms, adapter),
        WaitMode::Text {
            text,
            count,
            app,
            window_id,
        } => wait_for_text(
            TextWaitInput {
                text,
                expected_count: count,
                app,
                window_id,
                timeout_ms,
            },
            adapter,
            context,
        ),
        WaitMode::Event {
            event,
            app,
            window_id,
            window_title,
        } => crate::commands::wait_event::wait_for_event(
            crate::commands::wait_event_input::EventWaitInput {
                event,
                app,
                window_id,
                window_title,
                timeout_ms,
            },
            adapter,
            context.event_baseline().cloned(),
        ),
    }
}

fn wait_for_window(
    title: String,
    app: Option<String>,
    timeout_ms: u64,
    adapter: &dyn PlatformAdapter,
) -> Result<Value, AppError> {
    let start = Instant::now();
    let deadline = crate::Deadline::at(start, timeout_ms)?;
    let filter = WindowFilter {
        focused_only: false,
        app,
    };
    let last_observed: Cell<Option<Value>> = Cell::new(None);

    wait_poll::PollLoop::clock(deadline)
        .checked_before_step()
        .run(
            || match adapter.list_windows(&filter, deadline) {
                Ok(windows) => match windows.iter().find(|w| w.title.contains(&title)) {
                    Some(win) => PollOutcome::Ready(json!({
                        "found": true,
                        "window": win,
                        "elapsed_ms": start.elapsed().as_millis(),
                    })),
                    None => {
                        last_observed.set(Some(wait_timeout::window_observation(&windows)));
                        PollOutcome::Retry(None)
                    }
                },
                Err(err) if wait_timeout::is_deadline_expired(&err) => PollOutcome::Timeout,
                Err(err) if wait_poll::is_retryable_window_poll_error(&err) => {
                    PollOutcome::Retry(Some(wait_poll::retry_detail(&err)))
                }
                Err(err) => PollOutcome::Fatal(AppError::Adapter(err)),
            },
            |last_error| {
                wait_timeout::window(
                    &title,
                    filter.app.as_deref(),
                    timeout_ms,
                    last_error,
                    last_observed.take(),
                )
            },
        )
}

struct TextWaitInput {
    text: String,
    expected_count: Option<usize>,
    app: Option<String>,
    window_id: Option<String>,
    timeout_ms: u64,
}

fn wait_for_text(
    input: TextWaitInput,
    adapter: &dyn PlatformAdapter,
    context: &CommandContext,
) -> Result<Value, AppError> {
    let TextWaitInput {
        text,
        expected_count,
        app,
        window_id,
        timeout_ms,
    } = input;
    let start = Instant::now();
    let deadline = crate::Deadline::at(start, timeout_ms)?;
    let opts = crate::adapter::TreeOptions {
        max_depth: crate::locator::live_locator::ObservationRequest::MAX_RAW_DEPTH,
        ..crate::adapter::TreeOptions::default()
    };
    let normalized_text = search_text::normalize(&text);
    let mut scheduler = super::wait_scheduler::WaitScheduler::new(
        adapter,
        &crate::SignalFilter {
            app: app.clone(),
            process: None,
        },
        deadline,
    );

    wait_poll::poll_until(
        deadline,
        &mut scheduler,
        || match snapshot::build(
            adapter,
            &opts,
            app.as_deref(),
            window_id.as_deref(),
            deadline,
        ) {
            Ok(mut result) => {
                let matches = wait_text_match::find(&result.tree, &normalized_text, expected_count);
                let matched = match expected_count {
                    Some(expected) => result.complete && matches.len() == expected,
                    None => !matches.is_empty(),
                };
                if !matched {
                    return PollOutcome::Retry(None);
                }
                match text_match_response(
                    &mut result,
                    &text,
                    expected_count,
                    &matches,
                    context,
                    start,
                ) {
                    Ok(body) => PollOutcome::Ready(body),
                    Err(error) => PollOutcome::Fatal(error),
                }
            }
            Err(AppError::Adapter(err)) if wait_timeout::is_deadline_expired(&err) => {
                PollOutcome::Timeout
            }
            Err(AppError::Adapter(err)) if wait_poll::is_retryable_window_poll_error(&err) => {
                PollOutcome::Retry(Some(wait_poll::retry_detail(&err)))
            }
            Err(AppError::Adapter(mut err)) if err.code == ErrorCode::AmbiguousTarget => {
                err.suggestion = Some(
                        "Run `list-windows`, then repeat the wait with `--window-id <id>` for the window that holds the text; `wait --window <title> --app <app>` waits for the window itself.".into(),
                    );
                PollOutcome::Fatal(AppError::Adapter(err))
            }
            Err(err) => PollOutcome::Fatal(err),
        },
        |last_error| wait_timeout::text(&text, timeout_ms, expected_count, last_error),
    )
}

fn text_match_response(
    result: &mut snapshot::SnapshotResult,
    text: &str,
    expected_count: Option<usize>,
    matches: &[wait_text_match::TextMatch],
    context: &CommandContext,
    start: Instant,
) -> Result<Value, AppError> {
    let store = RefStore::for_session(context.session_id())?;
    let snapshot_id = result.save_refmap(&store, None)?;
    trace_artifacts::copy_refmap_if_full(context, &store, &snapshot_id, &result.refmap)?;
    result.bind_snapshot_id(snapshot_id.clone());
    emit_snapshot_saved(context, result)?;
    let elapsed = start.elapsed().as_millis();
    let found = matches.first();
    let mut body = json!({
        "found": true,
        "text": text,
        "ref": found
            .and_then(|found| found.ref_id.as_deref())
            .map(|ref_id| crate::refs::ref_token::qualify_ref_id(&snapshot_id, ref_id)),
        "role": found.map(|found| found.role.clone()),
        "snapshot_id": snapshot_id,
        "elapsed_ms": elapsed
    });
    if expected_count.is_some() {
        body["count"] = json!(matches.len());
    }
    Ok(body)
}

#[cfg(test)]
#[path = "wait_test_support.rs"]
mod test_support;

#[cfg(test)]
#[path = "wait_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "wait_scenario_count_tests.rs"]
mod scenario_count_tests;
#[cfg(test)]
#[path = "wait_scenario_menu_tests.rs"]
mod scenario_menu_tests;
#[cfg(test)]
#[path = "wait_scenario_tests.rs"]
mod scenario_tests;
#[cfg(test)]
#[path = "wait_surface_scenario_tests.rs"]
mod surface_scenario_tests;

#[cfg(test)]
#[path = "wait_element_tests.rs"]
mod element_tests;

#[cfg(test)]
#[path = "wait_predicate_tests.rs"]
mod predicate_tests;

#[cfg(test)]
#[path = "wait_resolution_tests.rs"]
mod resolution_tests;

#[cfg(test)]
#[path = "wait_deadline_tests.rs"]
mod deadline_tests;

#[cfg(test)]
#[path = "wait_window_retry_tests.rs"]
mod window_retry_tests;

#[cfg(test)]
#[path = "wait_window_scope_tests.rs"]
mod window_scope_tests;
