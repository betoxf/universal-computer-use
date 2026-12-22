//! Exhaustive interleaving check of `session end`, `session start` and trace
//! activity against the three GC steps.
//!
//! Property: GC removes a session only if, at the moment of removal, a manifest
//! read under the session's `refstore.lock` still matches the options and no
//! recent activity exists. A session that ended, or that wrote trace, between
//! the listing and the removal is never removed.
//!
//! The model runs the real functions: the GC steps are `list_sessions`,
//! `pre_screen` and `reap_locked` from `gc.rs`, and the other actors are
//! `end_session`, `start_session` and a trace segment write. Each step is
//! atomic with respect to the lock, which `end_session` and `reap_locked` both
//! take. Every ordering of the three GC steps against the three events is run:
//! 6 items, GC steps in order, 120 interleavings. The trace write itself is
//! assumed not to land inside `reap_locked`.

use super::gc::{pre_screen, reap_locked};
use super::*;
use crate::refs::refs_test_support::HomeGuard;
use crate::session::SessionTraceMode;
use std::fs;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    List,
    PreScreen,
    Reap,
    End,
    Touch,
    StartOther,
}

const ALL: [Step; 6] = [
    Step::List,
    Step::PreScreen,
    Step::Reap,
    Step::End,
    Step::Touch,
    Step::StartOther,
];

fn orderings() -> Vec<Vec<Step>> {
    let mut found = Vec::new();
    permute(&mut ALL.to_vec(), 0, &mut found);
    found
        .into_iter()
        .filter(|order| position(order, Step::List) < position(order, Step::PreScreen))
        .filter(|order| position(order, Step::PreScreen) < position(order, Step::Reap))
        .collect()
}

fn permute(items: &mut Vec<Step>, from: usize, found: &mut Vec<Vec<Step>>) {
    if from == items.len() {
        found.push(items.clone());
        return;
    }
    for index in from..items.len() {
        items.swap(from, index);
        permute(items, from + 1, found);
        items.swap(from, index);
    }
}

fn position(order: &[Step], step: Step) -> usize {
    order.iter().position(|item| *item == step).unwrap()
}

struct Run {
    target: String,
    other: Option<String>,
    listed: Vec<SessionManifest>,
    candidates: Vec<SessionManifest>,
    removed: Vec<String>,
}

fn old_unended_session() -> SessionManifest {
    let mut manifest = start_session(StartSessionOptions {
        name: None,
        trace: SessionTraceMode::On,
        ..Default::default()
    })
    .unwrap();
    manifest.created_at = 0;
    write_manifest(&manifest).unwrap();
    manifest
}

fn execute(order: &[Step], options: &GcOptions) -> Run {
    let target = old_unended_session();
    let mut run = Run {
        target: target.id.clone(),
        other: None,
        listed: Vec::new(),
        candidates: Vec::new(),
        removed: Vec::new(),
    };
    for step in order {
        match step {
            Step::List => run.listed = list_sessions().unwrap(),
            Step::PreScreen => {
                for listed in &run.listed {
                    if pre_screen(listed, options).unwrap() {
                        run.candidates.push(listed.clone());
                    }
                }
            }
            Step::Reap => {
                for candidate in &run.candidates {
                    if reap_locked(&candidate.id, options).unwrap() {
                        run.removed.push(candidate.id.clone());
                    }
                }
            }
            Step::End => {
                let _ = end_session(&target.id);
            }
            Step::Touch => {
                if let Ok(dir) = trace_dir(&target.id)
                    && dir.is_dir()
                {
                    fs::write(dir.join("1-1.jsonl"), b"{}\n").unwrap();
                }
            }
            Step::StartOther => {
                run.other = Some(
                    start_session(StartSessionOptions {
                        name: None,
                        trace: SessionTraceMode::On,
                        ..Default::default()
                    })
                    .unwrap()
                    .id,
                );
            }
        }
    }
    run
}

fn violation(order: &[Step], run: &Run) -> Option<String> {
    let reap = position(order, Step::Reap);
    let kept_by_end = position(order, Step::End) < reap;
    let kept_by_touch = position(order, Step::Touch) < reap;
    let target_removed = run.removed.contains(&run.target);
    if target_removed && (kept_by_end || kept_by_touch) {
        return Some("removed a session that ended or wrote trace before the removal".into());
    }
    if !target_removed && !kept_by_end && !kept_by_touch {
        return Some("kept an old idle session that nothing changed".into());
    }
    if run
        .other
        .as_ref()
        .is_some_and(|id| run.removed.contains(id))
    {
        return Some("removed a session started during the run".into());
    }
    None
}

#[test]
fn gc_never_removes_a_session_that_ended_or_was_used_after_it_was_listed() {
    let options = || GcOptions {
        ended_only: false,
        older_than: Some(Duration::from_secs(3600)),
    };
    let orders = orderings();
    assert_eq!(orders.len(), 120);
    let mut failures = Vec::new();
    for order in &orders {
        let _home = HomeGuard::new();
        let run = execute(order, &options());
        if let Some(reason) = violation(order, &run) {
            failures.push(format!("{reason}: {order:?}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} interleavings violate the property:\n{}",
        failures.len(),
        orders.len(),
        failures.join("\n")
    );
}
