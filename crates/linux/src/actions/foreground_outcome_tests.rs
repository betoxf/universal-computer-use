use std::cell::{Cell, RefCell};

use agent_desktop_core::{
    Action, ActionResult, ActionStep, AdapterError, ErrorCode, FrontView, InteractionPolicy,
};

use super::observed;
use crate::system::focus::focus_front::view_of;
use crate::system::x11::X11Client;

fn client(id: u32, pid: u32) -> X11Client {
    X11Client {
        shadow: (0, 0, 0, 0),
        id,
        hidden: false,
        pid: Some(pid),
        title: Default::default(),
        extents: None,
        bounds: None,
    }
}

const USER: u32 = 10;
const TARGET: u32 = 20;

fn desktop(active: u32, windows: &[(u32, u32)], stack: &[u32]) -> FrontView {
    let clients: Vec<X11Client> = windows.iter().map(|(id, pid)| client(*id, *pid)).collect();
    view_of(Some(active), &clients, stack)
}

fn quiet() -> FrontView {
    desktop(1, &[(1, USER), (2, TARGET)], &[2, 1])
}

fn dialog_below() -> FrontView {
    desktop(1, &[(1, USER), (2, TARGET), (3, TARGET)], &[3, 2, 1])
}

fn dialog_in_front() -> FrontView {
    desktop(3, &[(1, USER), (2, TARGET), (3, TARGET)], &[2, 1, 3])
}

fn done() -> Result<ActionResult, AdapterError> {
    Ok(ActionResult::from_execution(
        &Action::Click,
        vec![ActionStep::succeeded("do_action")],
    ))
}

fn run_against(reads: Vec<Option<FrontView>>) -> Result<ActionResult, AdapterError> {
    run_with(InteractionPolicy::headless(), reads, done)
}

fn run_with(
    policy: InteractionPolicy,
    reads: Vec<Option<FrontView>>,
    run: impl FnOnce() -> Result<ActionResult, AdapterError>,
) -> Result<ActionResult, AdapterError> {
    run_giving(policy, reads, || 0, run)
}

fn run_giving(
    policy: InteractionPolicy,
    reads: Vec<Option<FrontView>>,
    give_backs: impl Fn() -> u64,
    run: impl FnOnce() -> Result<ActionResult, AdapterError>,
) -> Result<ActionResult, AdapterError> {
    let next = Cell::new(0);
    let reads = RefCell::new(reads);
    observed(
        policy,
        || {
            let reads = reads.borrow();
            let at = next.get().min(reads.len() - 1);
            next.set(next.get() + 1);
            reads[at]
                .clone()
                .ok_or_else(|| AdapterError::app_unresponsive("the X11 display"))
        },
        give_backs,
        run,
    )
}

fn state_of(result: Result<ActionResult, AdapterError>) -> String {
    let details = match result {
        Ok(result) => result.details,
        Err(error) => error.details,
    };
    details.expect("details")["foreground"]
        .as_str()
        .expect("a state name")
        .to_owned()
}

#[test]
fn a_gtk4_open_button_that_raises_a_dialog_reports_an_observed_intrusion() {
    let desk = RefCell::new(quiet());
    let state = observed(
        InteractionPolicy::headless(),
        || Ok(desk.borrow().clone()),
        || 0,
        || {
            *desk.borrow_mut() = dialog_in_front();
            done()
        },
    );
    assert_eq!(state_of(state), "intrusion_observed");
}

fn gave_back_then_read() -> Vec<Option<FrontView>> {
    vec![
        Some(quiet()),
        Some(dialog_in_front()),
        Some(dialog_in_front()),
        Some(quiet()),
    ]
}

#[test]
fn a_front_that_the_adapter_gave_back_and_a_read_verified_reports_restored() {
    let given = Cell::new(0);
    let state = run_giving(
        InteractionPolicy::headless(),
        gave_back_then_read(),
        || given.get(),
        || {
            given.set(1);
            done()
        },
    );
    assert_eq!(state_of(state), "restored");
}

#[test]
fn a_front_that_came_back_by_itself_is_still_an_intrusion() {
    let state = run_against(gave_back_then_read());
    assert_eq!(state_of(state), "intrusion_observed");
}

#[test]
fn a_dialog_that_opens_below_the_front_is_preserved_but_seen() {
    let reads = vec![Some(quiet()), Some(dialog_below())];
    assert_eq!(state_of(run_against(reads)), "observed_front_preserved");
}

#[test]
fn an_action_that_changes_no_window_activates_nothing() {
    let reads = vec![Some(quiet()), Some(quiet())];
    assert_eq!(state_of(run_against(reads)), "no_explicit_activation");
}

#[test]
fn a_front_that_cannot_be_read_is_unobservable_before_or_after() {
    assert_eq!(
        state_of(run_against(vec![None, Some(quiet())])),
        "unobservable"
    );
    assert_eq!(
        state_of(run_against(vec![Some(quiet()), None])),
        "unobservable"
    );
}

#[test]
fn an_intrusion_whose_settle_read_fails_is_unobservable() {
    let reads = vec![Some(quiet()), Some(dialog_in_front()), None];
    assert_eq!(state_of(run_against(reads)), "unobservable");
}

#[test]
fn a_refused_action_carries_the_state_on_its_error() {
    let refused = run_with(InteractionPolicy::headless(), vec![Some(quiet())], || {
        Err(AdapterError::new(ErrorCode::ActionFailed, "refused"))
    });
    assert_eq!(state_of(refused), "no_explicit_activation");
}

#[test]
fn a_policy_that_lets_the_focus_move_reads_nothing_and_reports_nothing() {
    let reads = Cell::new(0);
    let result = observed(
        InteractionPolicy::focus_fallback(),
        || {
            reads.set(reads.get() + 1);
            Err(AdapterError::app_unresponsive("the X11 display"))
        },
        || 0,
        done,
    )
    .expect("the action ran");
    assert_eq!(reads.get(), 0);
    assert!(result.details.is_none());
}
