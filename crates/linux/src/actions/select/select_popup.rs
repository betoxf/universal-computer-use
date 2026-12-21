use agent_desktop_core::{
    Action, ActionResult, AdapterError, DeliveryObservation, DeliveryOutcome, DeliverySemantics,
    ErrorCode, NativeHandle,
};
use serde_json::json;

use super::select_index::with_current_row;
use super::select_verb::selected_child;
use crate::actions::call::{Target, resolve_verb};
use crate::actions::click::{
    POLL_STEP, deliver, invoke_verb, names_of, opens_popup, popup_inner, refusal, run_single_rung,
};
use crate::actions::select::{
    BusReader, SELECT_SETTLE, advertises_selection, children_of, container_target, handle_of,
    miss_error, no_route, parent_of, unchanged_is_ignored,
};
use crate::actions::toggle_state::set_expanded;
use crate::tree::AtspiElement;
use crate::tree::capabilities::action_names::verbs_for;
use crate::tree::capabilities::action_read::{NodeView, read_node_view};
use crate::tree::vocabulary::role_numbers::{COMBO_BOX, LABEL};
use crate::tree::vocabulary::states::EXPANDED;

const COMMIT_VERBS: [&str; 1] = ["default.activate"];
const POPOVER_CLIMB: usize = 6;
const LABEL_SCAN_LIMIT: usize = 64;
const LABEL_DEPTH_LIMIT: usize = 8;

pub(in crate::actions) fn is_popup_dropdown(
    target: &Target<'_>,
    view: &NodeView,
) -> Result<bool, AdapterError> {
    if view.role() != Some(COMBO_BOX) || !opens_popup(view) || advertises_selection(view) {
        return Ok(false);
    }
    Ok(popup_inner(target, verbs_for(&Action::Expand))?.is_some())
}

pub(in crate::actions) fn first_label(
    reader: &mut BusReader<'_>,
    root: &AtspiElement,
) -> Option<String> {
    let mut stack = vec![(root.clone(), 0usize)];
    let mut seen = 0;
    while let Some((node, depth)) = stack.pop() {
        seen += 1;
        if seen > LABEL_SCAN_LIMIT {
            return None;
        }
        let view = read_node_view(reader.bus, &handle_of(&node), reader.deadline).ok()?;
        if view.role() == Some(LABEL) {
            return view.name().map(str::to_owned);
        }
        if depth < LABEL_DEPTH_LIMIT {
            let (children, _) =
                children_of(reader.bus, &node, view.role(), reader.deadline).ok()?;
            stack.extend(children.into_iter().rev().map(|child| (child, depth + 1)));
        }
    }
    None
}

pub(in crate::actions) fn displayed_value(target: &Target<'_>) -> Option<String> {
    let inner = popup_inner(target, verbs_for(&Action::Expand)).ok()??;
    let inner_target = container_target(target, &inner).ok()?;
    let mut reader = BusReader::of(target);
    first_label(&mut reader, inner_target.element)
}

fn popover_of(
    reader: &mut BusReader<'_>,
    target: &Target<'_>,
    list: &AtspiElement,
) -> Result<Option<NativeHandle>, AdapterError> {
    let mut node = list.clone();
    for _ in 0..POPOVER_CLIMB {
        let Some(parent) = parent_of(reader.bus, &node, reader.deadline)? else {
            return Ok(None);
        };
        if parent.same_object(target.element) {
            return Ok(None);
        }
        let handle = handle_of(&parent);
        let view = read_node_view(reader.bus, &handle, reader.deadline)?;
        if view
            .action_names()
            .is_some_and(|names| resolve_verb(names, &COMMIT_VERBS).is_some())
        {
            return Ok(Some(handle));
        }
        node = parent;
    }
    Ok(None)
}

/// Where a commit reads the value the control shows afterwards: the label
/// inside the toggle of a drop down, or the first label of the list a combo
/// shows its current value in.
pub(in crate::actions) enum Shown<'a> {
    ToggleLabel,
    ListOf(&'a AtspiElement),
}

fn shown_value(
    reader: &mut BusReader<'_>,
    target: &Target<'_>,
    shown: &Shown<'_>,
) -> Option<String> {
    match shown {
        Shown::ToggleLabel => displayed_value(target),
        Shown::ListOf(list) => first_label(reader, list),
    }
}

fn choose(target: &Target<'_>, display_value: &str) -> Result<ActionResult, AdapterError> {
    let mut reader = BusReader::of(target);
    let hit = match search(&mut reader, target.element, display_value)? {
        Search::Found(hit) => hit,
        miss => return Err(miss_error(&miss)),
    };
    commit(
        &mut reader,
        target,
        &hit,
        display_value,
        &Shown::ToggleLabel,
    )
}

/// Commits the choice a search found in the list of an open popup: selects the
/// row in the list, whose index is proven first, then runs the default action
/// of the popover that holds the list, and waits for the value the control
/// shows to be the wanted one.
pub(in crate::actions) fn commit(
    reader: &mut BusReader<'_>,
    target: &Target<'_>,
    hit: &Hit<AtspiElement>,
    display_value: &str,
    shown: &Shown<'_>,
) -> Result<ActionResult, AdapterError> {
    let container = hit.container.clone().ok_or_else(no_route)?;
    let list_handle = handle_of(&container.node);
    let list = container_target(target, &list_handle)?;
    let popover_handle = popover_of(reader, target, &container.node)?.ok_or_else(|| {
        refusal(
            ErrorCode::ActionNotSupported,
            "The open popup has no default action that commits a choice",
            json!({ "selection_route": "no_commit" }),
        )
    })?;
    let popover = container_target(target, &popover_handle)?;
    let popover_view = popover.view()?;
    let names = names_of(&popover_view)?;
    let action = Action::Select(display_value.to_owned());
    let row = hit.row.as_ref().unwrap_or(&hit.item);
    let run = || {
        let chosen = super::select_index::write_counted(&list, row)?;
        if chosen == crate::actions::write::mutation::WriteReply::Absent {
            return Ok(DeliveryOutcome::NotDelivered);
        }
        let selected = selected_child(&list).ok_or_else(|| {
            AdapterError::new(ErrorCode::StaleRef, "The selected row is unreadable")
        });
        let committed = with_current_row(selected, row, || {
            invoke_verb(&popover, &action, names, &COMMIT_VERBS)
        })
        .map_err(|error| error.with_disposition(DeliverySemantics::unknown()));
        if matches!(
            committed,
            Ok(crate::actions::write::mutation::WriteReply::Absent)
        ) {
            return Ok(DeliveryOutcome::Delivered(DeliveryObservation::Unread));
        }
        deliver(committed, || {
            target.deadline.poll_until(
                SELECT_SETTLE,
                POLL_STEP,
                || {
                    shown_value(reader, target, shown)
                        .map(|shown| name_matches(&shown, display_value))
                },
                |matched| *matched == Some(true),
            )
        })
        .and_then(unchanged_is_ignored)
    };
    run_single_rung(&action, target.deadline, run)
}

pub(in crate::actions) fn value_already_shown(shown: Option<String>, display_value: &str) -> bool {
    shown.is_some_and(|shown| name_matches(&shown, display_value))
}

pub(in crate::actions) fn select_in_popup(
    target: &Target<'_>,
    display_value: &str,
    may_take_focus: bool,
) -> Result<ActionResult, AdapterError> {
    if value_already_shown(displayed_value(target), display_value) {
        return Ok(ActionResult::satisfied_without_delivery("select")
            .with_steps(vec![DeliveryOutcome::Satisfied.step("Action.DoAction")]));
    }
    if !may_take_focus {
        return Err(agent_desktop_core::foreground_denied(
            "Opening this drop-down takes the keyboard, which the interaction policy does not allow",
            "popup",
            "select",
            agent_desktop_core::InteractionPolicy::headless(),
        ));
    }
    set_expanded(target, true)?;
    let outcome = choose(target, display_value);
    let still_open = target
        .view()
        .ok()
        .and_then(|view| view.state(EXPANDED))
        .unwrap_or(false);
    if still_open {
        let _ = set_expanded(target, false);
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::value_already_shown;

    #[test]
    fn a_drop_down_that_shows_the_wanted_value_needs_no_popup() {
        assert!(value_already_shown(Some(" gamma ".to_owned()), "Gamma"));
        assert!(!value_already_shown(Some("Beta".to_owned()), "Gamma"));
        assert!(!value_already_shown(None, "Gamma"));
    }
}

pub(crate) const NODE_LIMIT: usize = 2048;
pub(crate) const DEPTH_LIMIT: usize = 8;

pub(crate) struct Inspected {
    pub(crate) name: Option<String>,
    pub(crate) selection: bool,
    pub(crate) selectable: bool,
}

pub(crate) trait ItemReader {
    type Node: Clone;

    fn inspect(&mut self, node: &Self::Node) -> Result<Inspected, AdapterError>;

    /// The children of `node` and whether they are all of them.
    fn children(&mut self, node: &Self::Node) -> Result<(Vec<Self::Node>, bool), AdapterError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Container<N> {
    pub(crate) node: N,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hit<N> {
    pub(crate) item: N,
    pub(crate) container: Option<Container<N>>,
    pub(crate) row: Option<N>,
    pub(crate) own: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Search<N> {
    Found(Hit<N>),
    Ambiguous,
    NotFound { selectable: bool },
    Incomplete,
}

pub(crate) fn name_matches(name: &str, wanted: &str) -> bool {
    name.trim().to_lowercase() == wanted.trim().to_lowercase()
}

struct Pending<N> {
    node: N,
    depth: usize,
    container: Option<Container<N>>,
    row: Option<N>,
}

pub(crate) fn search<R: ItemReader>(
    reader: &mut R,
    root: &R::Node,
    wanted: &str,
) -> Result<Search<R::Node>, AdapterError> {
    let mut stack = vec![Pending {
        node: root.clone(),
        depth: 0,
        container: None,
        row: None,
    }];
    let mut seen = 0;
    let mut selectable = false;
    let mut incomplete = false;
    let mut found: Option<Hit<R::Node>> = None;
    while let Some(pending) = stack.pop() {
        if seen >= NODE_LIMIT {
            incomplete = true;
            break;
        }
        seen += 1;
        let inspected = match reader.inspect(&pending.node) {
            Ok(inspected) => inspected,
            Err(error) if pending.depth == 0 => return Err(error),
            Err(_) => {
                incomplete = true;
                continue;
            }
        };
        selectable |= inspected.selectable;
        let matched = inspected
            .name
            .as_deref()
            .is_some_and(|name| name_matches(name, wanted));
        if matched {
            if found.is_some() {
                return Ok(Search::Ambiguous);
            }
            found = Some(Hit {
                item: pending.node,
                container: pending.container,
                row: pending.row,
                own: pending.depth == 0,
            });
            continue;
        }
        let children = match reader.children(&pending.node) {
            Ok((children, whole)) => {
                incomplete |= !whole;
                children
            }
            Err(error) if pending.depth == 0 => return Err(error),
            Err(_) => {
                incomplete = true;
                continue;
            }
        };
        if pending.depth >= DEPTH_LIMIT {
            incomplete |= !children.is_empty();
            continue;
        }
        for child in children.into_iter().rev() {
            let container = if inspected.selection {
                Some(Container {
                    node: pending.node.clone(),
                })
            } else {
                pending.container.clone()
            };
            let row = if inspected.selection {
                Some(child.clone())
            } else {
                pending.row.clone()
            };
            stack.push(Pending {
                node: child,
                depth: pending.depth + 1,
                container,
                row,
            });
        }
    }
    if incomplete {
        return Ok(Search::Incomplete);
    }
    Ok(match found {
        Some(hit) => Search::Found(hit),
        None => Search::NotFound { selectable },
    })
}

#[cfg(test)]
#[path = "select_search_tests.rs"]
mod select_search_tests;
