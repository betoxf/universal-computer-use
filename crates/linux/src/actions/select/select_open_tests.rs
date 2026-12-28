use agent_desktop_core::{
    ActionStep, AdapterError, Deadline, DeliveryDisposition, DeliveryObservation,
    DeliverySemantics, ErrorCode,
};

use super::*;
use crate::actions::select::select_route::by_pointer_result;
use crate::actions::select::select_test_support::RecordingPointer;

const OWNER: &str = "/combo";
const CHOICE: &str = "/bravo";

struct Scripted<'a> {
    pointer: &'a RecordingPointer,
    collapsed_at_start: bool,
    opens_on_click: bool,
}

impl Scripted<'_> {
    fn owner_clicked(&self) -> bool {
        self.pointer
            .clicked
            .borrow()
            .iter()
            .any(|path| path == OWNER)
    }

    fn open(&self, owner: &AtspiElement) -> Result<Vec<ActionStep>, AdapterError> {
        open_owner(
            self.pointer,
            owner,
            deadline(),
            || self.collapsed_at_start,
            || !self.collapsed_at_start || (self.owner_clicked() && self.opens_on_click),
        )
    }
}

fn element(path: &str) -> AtspiElement {
    AtspiElement::new(":1.2", path, 7)
}

fn deadline() -> Deadline {
    Deadline::after(5_000).expect("a five second deadline builds")
}

fn select_choice(script: &Scripted<'_>) -> Result<agent_desktop_core::ActionResult, AdapterError> {
    let pointer = script.pointer;
    let opened = script.open(&element(OWNER))?;
    let chosen = pointer
        .click(&element(CHOICE))
        .and_then(|steps| by_pointer_result(steps, DeliveryObservation::Verified));
    after_opened(opened, chosen)
}

#[test]
fn a_choice_of_a_collapsed_combo_is_clicked_after_the_combo_opens() {
    let pointer = RecordingPointer::default();
    let script = Scripted {
        pointer: &pointer,
        collapsed_at_start: true,
        opens_on_click: true,
    };
    let result = select_choice(&script).expect("the choice is selected");
    assert_eq!(*pointer.clicked.borrow(), [OWNER, CHOICE]);
    assert_eq!(result.steps.len(), 2);
    assert_eq!(
        result.disposition().delivery(),
        DeliveryDisposition::DeliveredVerified
    );
}

#[test]
fn a_choice_that_never_shows_is_action_failed_and_the_opening_click_is_reported_sent() {
    let pointer = RecordingPointer::default();
    let script = Scripted {
        pointer: &pointer,
        collapsed_at_start: true,
        opens_on_click: false,
    };
    let error = select_choice(&script).expect_err("the choice never shows");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(
        error.details.as_ref().expect("details")["kind"],
        OPTION_NOT_SHOWN_KIND
    );
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    assert_eq!(*pointer.clicked.borrow(), [OWNER]);
}

#[test]
fn a_choice_of_an_open_combo_is_clicked_without_touching_the_combo() {
    let pointer = RecordingPointer::default();
    let script = Scripted {
        pointer: &pointer,
        collapsed_at_start: false,
        opens_on_click: true,
    };
    select_choice(&script).expect("the choice is selected");
    assert_eq!(*pointer.clicked.borrow(), [CHOICE]);
}

#[test]
fn a_refused_choice_click_after_the_combo_opened_is_not_called_unsent() {
    let opened = vec![ActionStep::succeeded("XTEST.click")];
    let refusal = AdapterError::new(ErrorCode::ActionFailed, "hit test unproven")
        .with_disposition(DeliverySemantics::not_delivered());
    let error = after_opened(opened, Err(refusal.clone())).expect_err("the refusal stands");
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    let untouched = after_opened(Vec::new(), Err(refusal)).expect_err("the refusal stands");
    assert_eq!(untouched.disposition, DeliverySemantics::not_delivered());
}

#[test]
fn a_choice_with_no_combo_is_never_opened() {
    let bus = crate::system::SharedBus::default();
    let handle = element(CHOICE).into_native_handle();
    let target = crate::actions::call::Target {
        bus: &bus,
        caps: crate::actions::call::test_caps(),
        handle: &handle,
        element: crate::tree::atspi_element(&handle).expect("element"),
        deadline: deadline(),
    };
    let pointer = RecordingPointer::default();
    let steps = open_combo_of(&target, &element(CHOICE), &pointer).expect("no combo");
    assert!(steps.is_empty());
    assert!(pointer.clicked.borrow().is_empty());
}
