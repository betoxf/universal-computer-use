#[cfg(test)]
use crate::AccessibilityNode;
#[cfg(test)]
use crate::commands::query;
use crate::{
    AppError, IdentityPredicate, LocatorQuery, StatePredicate, adapter::PlatformAdapter,
    context::CommandContext, locator::live_locator::LocatorSelection, tree::search_text,
};
use serde_json::Value;

const DEFAULT_LIMIT: usize = 50;

/// Match-criteria fields: how a candidate element is identified. Grouped out
/// of [`FindArgs`] to keep it under the repo's field-count limit.
pub struct FindFilterArgs {
    pub role: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub native_id: Option<String>,
    pub value: Option<String>,
    pub text: Option<String>,
    pub exact: bool,
}

/// Result-shaping fields: which of the matches to return. `FindSelectionArgs::resolve`
/// turns them into the one mode they select, and refuses more than one.
pub struct FindSelectionArgs {
    pub count: bool,
    pub first: bool,
    pub last: bool,
    pub nth: Option<usize>,
    pub limit: Option<usize>,
}

/// How many matches a find answers with. Resolved once from the flags, so the
/// traversal and the response shape can never disagree about the mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FindSelection {
    All,
    Count,
    First,
    Last,
    Nth(usize),
    Limit(usize),
}

impl FindSelectionArgs {
    /// Reads the mutually exclusive result-shaping flags into the mode they
    /// select. More than one mode is a caller error, not a precedence rule.
    pub(crate) fn resolve(&self) -> Result<FindSelection, AppError> {
        let mode = match (self.count, self.first, self.last, self.nth, self.limit) {
            (true, false, false, None, None) => FindSelection::Count,
            (false, true, false, None, None) => FindSelection::First,
            (false, false, true, None, None) => FindSelection::Last,
            (false, false, false, Some(index), None) => FindSelection::Nth(index),
            (false, false, false, None, Some(limit)) => FindSelection::Limit(limit),
            (false, false, false, None, None) => FindSelection::All,
            _ => {
                return Err(AppError::invalid_input_with_suggestion(
                    "find accepts only one result-shaping mode",
                    "Use one of --count, --first, --last, --nth, or --limit.",
                ));
            }
        };
        Ok(mode)
    }
}

impl FindSelection {
    /// The traversal selection this mode asks for. A zero limit is the caller
    /// asking for every match, and no limit at all means the shipped default.
    pub(crate) fn locator_selection(self) -> LocatorSelection {
        match self {
            Self::Count => LocatorSelection::Count,
            Self::First => LocatorSelection::First,
            Self::Last => LocatorSelection::Last,
            Self::Nth(index) => LocatorSelection::Nth(saturated_u32(index)),
            Self::Limit(0) => LocatorSelection::All { limit: None },
            Self::Limit(limit) => LocatorSelection::Limit(saturated_u32(limit)),
            Self::All => LocatorSelection::All {
                limit: Some(saturated_u32(DEFAULT_LIMIT)),
            },
        }
    }

    /// Only a count answers without reading the nodes that matched.
    pub(crate) fn is_count(self) -> bool {
        matches!(self, Self::Count)
    }

    /// The modes that answer with the one match they selected.
    pub(crate) fn answers_with_one_match(self) -> bool {
        matches!(self, Self::First | Self::Last | Self::Nth(_))
    }
}

fn saturated_u32(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

pub struct FindArgs {
    pub app: Option<String>,
    pub window_id: Option<String>,
    pub root: Option<String>,
    pub surface: crate::SnapshotSurface,
    pub filter: FindFilterArgs,
    pub states: Vec<StatePredicate>,
    pub selection: FindSelectionArgs,
    pub timeout_ms: Option<u64>,
}

pub fn execute(
    args: FindArgs,
    adapter: &dyn PlatformAdapter,
    context: &CommandContext,
) -> Result<Value, AppError> {
    let selection = args.selection.resolve()?;
    super::surface_scope::reject_root_with_surface("find", args.root.as_deref(), args.surface)?;
    adapter.check_surface_support(args.surface)?;
    let query = locator_query_from_args(&args)?;
    query.validate_states().map_err(AppError::Adapter)?;

    live::execute(&args, &selection, &query, adapter, context).map_err(name_the_traversal_remedy)
}

/// A traversal that ran out of budget on a large tree is not evidence the
/// target is unresponsive, which is what the shared timeout suggestion says.
/// The caller has two real levers here - a bigger budget, or a narrower
/// search - so this names them instead of sending them to inspect a healthy
/// app. A timeout that declares retrying cannot help keeps its own suggestion,
/// because a bigger budget is not a lever for it. Applied at this boundary
/// rather than in the shared constructor, which every other command reaches
/// and whose wording is asserted on elsewhere.
fn name_the_traversal_remedy(error: AppError) -> AppError {
    let AppError::Adapter(adapter_error) = error else {
        return error;
    };
    if adapter_error.code != crate::ErrorCode::Timeout || !adapter_error.permits_retry_by_default()
    {
        return AppError::Adapter(adapter_error);
    }
    AppError::Adapter(adapter_error.with_suggestion(
        "The search ran out of budget before it could answer. Raise --timeout-ms, or narrow the search with --root, --surface, or a more specific role and name.",
    ))
}

pub fn parse_state_flag(raw: &str) -> Result<StatePredicate, AppError> {
    let (token, expected) = match raw.split_once('=') {
        Some((token, value)) => {
            let expected = match value {
                "true" | "1" => Some(true),
                "false" | "0" => Some(false),
                _ => {
                    return Err(AppError::invalid_input_with_suggestion(
                        format!("Invalid state flag value '{value}' in '{raw}'"),
                        "Use TOKEN, TOKEN=true, or TOKEN=false.",
                    ));
                }
            };
            (token, expected)
        }
        None => (raw, None),
    };
    Ok(StatePredicate {
        token: token.to_string(),
        expected,
    })
}

fn locator_query_from_args(args: &FindArgs) -> Result<LocatorQuery, AppError> {
    Ok(LocatorQuery {
        identity: IdentityPredicate {
            role: args.filter.role.clone(),
            name: args.filter.name.as_deref().map(search_text::normalize),
            description: args
                .filter
                .description
                .as_deref()
                .map(search_text::normalize),
            native_id: args.filter.native_id.clone(),
            value: args.filter.value.as_deref().map(search_text::normalize),
        },
        has_text: args.filter.text.as_deref().map(search_text::normalize),
        exact: args.filter.exact,
        states: args.states.clone(),
        ..LocatorQuery::default()
    })
}

#[cfg(test)]
fn collect_snapshot_matches(
    node: &AccessibilityNode,
    query: &LocatorQuery,
    path: &mut Vec<String>,
    matches: &mut Vec<Value>,
    max_matches: Option<usize>,
) -> bool {
    if max_matches.is_some_and(|limit| matches.len() >= limit) {
        return true;
    }
    if query::node_matches(node, query) {
        let interactive = node.ref_id.is_some();
        matches.push(
            serde_json::to_value(crate::locator::live_locator::LocatorMatchData {
                ref_id: node.ref_id.clone(),
                role: node.role.clone(),
                name: node.identity.name.clone().unwrap_or_default(),
                value: node.identity.value.clone(),
                states: node.presentation.states.clone(),
                interactive,
                path: path.clone(),
            })
            .unwrap(),
        );
        if max_matches.is_some_and(|limit| matches.len() >= limit) {
            return true;
        }
    }

    let label = node
        .identity
        .name
        .as_deref()
        .or(node.identity.value.as_deref())
        .map(|label| format!("{}:{label}", node.role))
        .unwrap_or_else(|| node.role.clone());
    path.push(label);

    for child in &node.children {
        if collect_snapshot_matches(child, query, path, matches, max_matches) {
            path.pop();
            return true;
        }
    }

    path.pop();
    false
}

#[path = "find_live.rs"]
mod live;

#[cfg(test)]
#[path = "find_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "find_live_test_support.rs"]
mod test_support;

#[cfg(test)]
#[path = "find_rooted_tests.rs"]
mod rooted_tests;

#[cfg(test)]
#[path = "find_live_tests.rs"]
mod live_tests;
