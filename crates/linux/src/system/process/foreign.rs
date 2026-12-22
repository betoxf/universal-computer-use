//! Processes that live in another PID namespace.
//!
//! A bus daemon answers in its own namespace, so when its peer is not local
//! every process id it reports may name a different process here. Such a
//! process is recorded with a token made of the bus guid and its unique name.
//! The token stands in for its `/proc` facts, and no read or signal ever goes
//! to the number.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use super::process_facts::ProcessFacts;

const PREFIX: &str = "bus:";

struct Foreign {
    primary: String,
    adopted: bool,
}

static FOREIGN: Mutex<Option<HashMap<u32, Foreign>>> = Mutex::new(None);

/// The token recorded for `pid`, when the bus said it is not a local process.
pub(crate) fn token(pid: u32) -> Option<String> {
    FOREIGN
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()?
        .get(&pid)
        .map(|entry| entry.primary.clone())
}

pub(crate) fn facts(token: String) -> ProcessFacts {
    ProcessFacts {
        executable: None,
        comm: String::new(),
        exe_basename: None,
        instance: token,
    }
}

pub(crate) fn is_foreign_instance(instance: &str) -> bool {
    instance.starts_with(PREFIX)
}

pub(crate) fn instance_of(guid: &str, unique_name: &str) -> String {
    format!("{PREFIX}{guid}:{unique_name}")
}

fn parse_token(token: &str) -> Option<(&str, &str)> {
    token.strip_prefix(PREFIX)?.split_once(':')
}

pub(crate) fn record(pid: u32, token: String) {
    if pid == std::process::id() {
        return;
    }
    let mut foreign = FOREIGN.lock().unwrap_or_else(PoisonError::into_inner);
    let entries = foreign.get_or_insert_with(HashMap::new);
    match entries.get_mut(&pid) {
        Some(entry) => {
            if let (Some((old_guid, old_name)), Some((new_guid, new_name))) =
                (parse_token(&entry.primary), parse_token(&token))
                && new_name.starts_with(':')
                && (old_guid == new_guid || (!entry.adopted && !old_name.starts_with(':')))
            {
                entry.primary = token;
                entry.adopted = false;
            }
        }
        None => {
            entries.insert(
                pid,
                Foreign {
                    primary: token,
                    adopted: false,
                },
            );
        }
    }
}

/// Records a pid the caller knows is foreign from the token that came with it,
/// so a later read of that pid in this process never goes to `/proc`.
pub(crate) fn adopt(pid: u32, instance: Option<&str>) {
    if pid == std::process::id() {
        return;
    }
    if let Some(token) = instance.filter(|token| is_foreign_instance(token)) {
        FOREIGN
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert_with(HashMap::new)
            .insert(
                pid,
                Foreign {
                    primary: token.to_owned(),
                    adopted: true,
                },
            );
    }
}

#[cfg(test)]
#[path = "foreign_tests.rs"]
pub(crate) mod tests;
