//! `snapshot --since`: a per-node record saved beside each plain snapshot, and
//! a later snapshot of the same target reported as a delta against it.
//!
//! A node is keyed by child-index path plus role, so a moved node is one
//! removal and one addition. The digest covers the printed fields, except a
//! `secure` node's value, which is neither stored nor compared.

use crate::{
    AccessibilityNode, AppError, NodeIdentity, ProcessId, SnapshotSurface,
    adapter::TreeOptions,
    refs::{MAX_REFMAP_BYTES, ref_token::qualify_ref_id, refs_store::RefStore},
    snapshot::SnapshotResult,
    tree::state,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub(crate) const BASELINE_FILE: &str = "baseline.json";

#[derive(Serialize, Deserialize)]
pub(crate) struct Baseline {
    #[serde(skip)]
    snapshot_id: String,
    scope: SnapshotScope,
    complete: bool,
    nodes: Vec<BaselineNode>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct SnapshotScope {
    app_name: String,
    pid: ProcessId,
    process_instance: Option<String>,
    window_id: Option<String>,
    surface: SnapshotSurface,
    max_depth: u8,
    interactive_only: bool,
    compact: bool,
    include_bounds: bool,
    skeleton: bool,
}

#[derive(Serialize, Deserialize)]
struct BaselineNode {
    #[serde(rename = "p")]
    path: String,
    #[serde(rename = "r")]
    role: String,
    #[serde(rename = "e", default, skip_serializing_if = "Option::is_none")]
    local_ref: Option<String>,
    #[serde(rename = "d")]
    digest: u64,
}

impl BaselineNode {
    fn key(&self) -> String {
        format!("{}:{}", self.path, self.role)
    }
}

struct Fnv(u64);

impl std::io::Write for Fnv {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        for byte in bytes {
            self.0 = (self.0 ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn digest(node: &AccessibilityNode) -> u64 {
    let secure = node.presentation.states.iter().any(|s| s == state::SECURE);
    let redacted;
    let identity = if secure {
        redacted = NodeIdentity {
            value: None,
            ..node.identity.clone()
        };
        &redacted
    } else {
        &node.identity
    };
    let mut hasher = Fnv(0xcbf2_9ce4_8422_2325);
    let shown = (
        &node.role,
        identity,
        &node.presentation,
        node.children_count,
        node.subtree_truncated,
    );
    let _ = serde_json::to_writer(&mut hasher, &shown);
    hasher.0
}

fn scope_of(result: &SnapshotResult, opts: &TreeOptions) -> SnapshotScope {
    let source = result.owner.ref_source(opts.surface);
    SnapshotScope {
        app_name: result.owner.app_name().to_owned(),
        pid: source.pid,
        process_instance: source.process_instance.map(str::to_owned),
        window_id: source.window_id.map(str::to_owned),
        surface: opts.surface,
        max_depth: opts.max_depth,
        interactive_only: opts.interactive_only,
        compact: opts.compact,
        include_bounds: opts.include_bounds,
        skeleton: opts.skeleton,
    }
}

fn walk<'a>(
    node: &'a AccessibilityNode,
    path: &str,
    visit: &mut impl FnMut(&str, &'a AccessibilityNode),
) {
    visit(path, node);
    for (index, child) in node.children.iter().enumerate() {
        walk(child, &format!("{path}.{index}"), visit);
    }
}

const NODE_OVERHEAD: u64 = 40;

/// The records of `node` and its subtree, or `None` as soon as their running
/// size passes `budget`, so an oversized tree is never fully recorded.
fn nodes_of(
    node: &AccessibilityNode,
    path: &str,
    budget: &mut u64,
    out: &mut Vec<BaselineNode>,
) -> Option<()> {
    let cost = NODE_OVERHEAD
        + (path.len() + node.role.len() + node.ref_id.as_ref().map_or(0, String::len)) as u64;
    *budget = budget.checked_sub(cost)?;
    out.push(BaselineNode {
        path: path.to_string(),
        role: node.role.clone(),
        local_ref: node.ref_id.clone(),
        digest: digest(node),
    });
    for (index, child) in node.children.iter().enumerate() {
        nodes_of(child, &format!("{path}.{index}"), budget, out)?;
    }
    Some(())
}

impl Baseline {
    /// The record saved with a plain snapshot, or `None` when it would pass
    /// the refmap size cap. Such a snapshot cannot be a `--since` baseline.
    pub(crate) fn capture(result: &SnapshotResult, opts: &TreeOptions) -> Option<Vec<u8>> {
        let (mut nodes, mut budget) = (Vec::new(), MAX_REFMAP_BYTES);
        nodes_of(&result.tree, "0", &mut budget, &mut nodes)?;
        let baseline = Self {
            snapshot_id: String::new(),
            scope: scope_of(result, opts),
            complete: result.complete && result.identity_unproven.is_none(),
            nodes,
        };
        let bytes = serde_json::to_vec(&baseline).ok()?;
        (bytes.len() as u64 <= MAX_REFMAP_BYTES).then_some(bytes)
    }

    /// Reads the baseline of `snapshot_id`. A missing snapshot is
    /// `SNAPSHOT_NOT_FOUND`; one saved without a record is `INVALID_ARGS`.
    pub(crate) fn load(store: &RefStore, snapshot_id: &str) -> Result<Self, AppError> {
        let dir = store.active_snapshot_dir(snapshot_id)?;
        let bytes = match crate::storage::private_file::read_private_bounded(
            &dir.join(BASELINE_FILE),
            MAX_REFMAP_BYTES,
        ) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(if dir.is_dir() {
                    AppError::invalid_input_with_suggestion(
                        format!("Snapshot '{snapshot_id}' has no baseline to compare against"),
                        "Use the snapshot_id of a plain snapshot, not a --root or wait result, and not an oversized tree.",
                    )
                } else {
                    AppError::Adapter(crate::AdapterError::snapshot_not_found(snapshot_id))
                });
            }
            Err(error) => return Err(error.into()),
        };
        let mut baseline: Self = serde_json::from_slice(&bytes)?;
        baseline.snapshot_id = snapshot_id.to_string();
        Ok(baseline)
    }

    /// Fails with `INVALID_ARGS` when `result` is not a snapshot of the same
    /// window, app, surface and option set. Run it before the new snapshot is
    /// saved, so a mismatch leaves the store untouched.
    pub(crate) fn check_scope(
        &self,
        result: &SnapshotResult,
        opts: &TreeOptions,
    ) -> Result<(), AppError> {
        if self.scope == scope_of(result, opts) {
            return Ok(());
        }
        Err(AppError::invalid_input_with_suggestion(
            format!(
                "Snapshot '{}' was taken of another window, app, surface or option set",
                self.snapshot_id
            ),
            "Compare snapshots of the same target with the same flags, or run snapshot without --since.",
        ))
    }

    /// Adds `since` and `unchanged: true` or a `delta` to `body`, which must
    /// not carry the tree. `removed` is only reported when both reads were
    /// complete: a node a truncated read did not reach is not known to be gone.
    pub(crate) fn apply(&self, result: &SnapshotResult, body: &mut Value) {
        let since = self.snapshot_id.as_str();
        let known: HashMap<String, &BaselineNode> =
            self.nodes.iter().map(|node| (node.key(), node)).collect();
        let (mut added, mut updated, mut seen) = (Vec::new(), Vec::new(), HashSet::new());
        walk(&result.tree, "0", &mut |path, node| {
            let key = format!("{path}:{}", node.role);
            match known.get(&key) {
                None => added.push(shallow(path, node)),
                Some(old) if old.digest != digest(node) => updated.push(shallow(path, node)),
                Some(_) => {}
            }
            seen.insert(key);
        });
        let both_complete = self.complete && result.complete && result.identity_unproven.is_none();
        let removed: Vec<Value> = if both_complete {
            let gone = self.nodes.iter().filter(|node| !seen.contains(&node.key()));
            gone.map(|node| removed_entry(node, since)).collect()
        } else {
            Vec::new()
        };
        if let Some(fields) = body.as_object_mut() {
            fields.insert("since".into(), json!(since));
            if both_complete && added.is_empty() && updated.is_empty() && removed.is_empty() {
                fields.insert("unchanged".into(), json!(true));
            } else {
                let delta = json!({ "added": added, "updated": updated, "removed": removed });
                fields.insert("delta".into(), delta);
            }
        }
    }
}

fn shallow(path: &str, node: &AccessibilityNode) -> Value {
    let flat = AccessibilityNode {
        ref_id: node.ref_id.clone(),
        role: node.role.clone(),
        identity: node.identity.clone(),
        presentation: node.presentation.clone(),
        children_count: node.children_count,
        subtree_truncated: node.subtree_truncated,
        children: Vec::new(),
    };
    let mut value = serde_json::to_value(flat).unwrap_or(Value::Null);
    value["path"] = json!(path);
    value
}

fn removed_entry(node: &BaselineNode, since: &str) -> Value {
    let mut entry = json!({ "path": node.path, "role": node.role });
    if let Some(local) = &node.local_ref {
        entry["ref_id"] = json!(qualify_ref_id(since, local));
    }
    entry
}

#[cfg(test)]
#[path = "since_tests.rs"]
mod tests;
