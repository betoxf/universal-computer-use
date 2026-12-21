//! Disposition properties of action delivery over every combination of action
//! kind, execution outcome, pre-witness and post-witness.

use super::*;
use crate::{ActionOps, Deadline, InputOps, ObservationOps, SystemOps};
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    SetValue,
    Clear,
    Expand,
    Collapse,
    TypeText,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Outcome {
    Accepted,
    Refused,
    Uncertain,
    ReportedUnsent,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Witness {
    Matching,
    Mismatching,
    StaleRef,
    Unreadable,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Pre {
    Readable,
    Unreadable,
}

const KINDS: [Kind; 5] = [
    Kind::SetValue,
    Kind::Clear,
    Kind::Expand,
    Kind::Collapse,
    Kind::TypeText,
];
const OUTCOMES: [Outcome; 4] = [
    Outcome::Accepted,
    Outcome::Refused,
    Outcome::Uncertain,
    Outcome::ReportedUnsent,
];
const WITNESSES: [Witness; 4] = [
    Witness::Matching,
    Witness::Mismatching,
    Witness::StaleRef,
    Witness::Unreadable,
];
const PRES: [Pre; 2] = [Pre::Readable, Pre::Unreadable];

struct Recorder {
    kind: Kind,
    outcome: Outcome,
    pre: Pre,
    post: Witness,
    reads: AtomicUsize,
    sends: AtomicUsize,
}

impl Recorder {
    fn new(kind: Kind, outcome: Outcome, pre: Pre, post: Witness) -> Self {
        Self {
            kind,
            outcome,
            pre,
            post,
            reads: AtomicUsize::new(0),
            sends: AtomicUsize::new(0),
        }
    }
}

impl ObservationOps for Recorder {
    fn get_live_element(&self, _: &NativeHandle, _: Deadline) -> Result<LiveElement, AdapterError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        if self.sends.load(Ordering::SeqCst) == 0 {
            return match self.pre {
                Pre::Readable => Ok(element(Some(""), &[])),
                Pre::Unreadable => Err(AdapterError::timeout("pre-read")),
            };
        }
        match self.post {
            Witness::Matching | Witness::Mismatching => Ok(self.post_element()),
            Witness::StaleRef => Err(AdapterError::stale_ref("@e1")),
            Witness::Unreadable => Err(AdapterError::timeout("post-read")),
        }
    }

    fn get_text_selection(
        &self,
        _: &NativeHandle,
        _: Deadline,
    ) -> Result<Option<std::ops::Range<usize>>, AdapterError> {
        Ok(None)
    }
}

impl ActionOps for Recorder {
    fn execute_action(
        &self,
        _: &NativeHandle,
        _: ActionRequest,
        _: &InteractionLease,
    ) -> Result<ActionResult, AdapterError> {
        self.sends.fetch_add(1, Ordering::SeqCst);
        match self.outcome {
            Outcome::Accepted => Ok(ActionResult::delivered_unverified("fake")),
            Outcome::Refused => Err(AdapterError::new(
                ErrorCode::ActionNotSupported,
                "this element has no such affordance",
            )),
            Outcome::Uncertain => Err(AdapterError::timeout("native delivery")
                .with_disposition(DeliverySemantics::uncertain())),
            Outcome::ReportedUnsent => Err(AdapterError::timeout("refused before writing")
                .with_disposition(DeliverySemantics::not_delivered())),
        }
    }
}

impl InputOps for Recorder {}
impl SystemOps for Recorder {}

impl Outcome {
    fn wrote(self) -> bool {
        matches!(self, Self::Accepted | Self::Uncertain)
    }
}

fn element(value: Option<&str>, states: &[&str]) -> LiveElement {
    LiveElement {
        identity: crate::adapter::live_identity("field"),
        state: crate::ElementState {
            role: "textfield".into(),
            states: states.iter().map(|state| state.to_string()).collect(),
            value: value.map(str::to_string),
            enabled: Some(true),
            hidden: Some(false),
            offscreen: Some(false),
        },
        states_complete: true,
        bounds: None,
        available_actions: vec![],
    }
}

fn action(kind: Kind) -> Action {
    match kind {
        Kind::SetValue => Action::SetValue("alpha".into()),
        Kind::Clear => Action::Clear,
        Kind::Expand => Action::Expand,
        Kind::Collapse => Action::Collapse,
        Kind::TypeText => Action::TypeText("typed".into()),
    }
}

fn verdict(result: &Result<ActionResult, AdapterError>) -> DeliverySemantics {
    match result {
        Ok(result) => result.disposition(),
        Err(error) => error.disposition,
    }
}

impl Recorder {
    fn post_element(&self) -> LiveElement {
        let matching = self.post == Witness::Matching;
        let expanded: &[&str] = &["expanded"];
        let none: &[&str] = &[];
        match self.kind {
            Kind::SetValue => element(Some(if matching { "alpha" } else { "beta" }), none),
            Kind::Clear => element(Some(if matching { "" } else { "kept" }), none),
            Kind::Expand => element(Some(""), if matching { expanded } else { none }),
            Kind::Collapse => element(Some(""), if matching { none } else { expanded }),
            Kind::TypeText => element(Some(if matching { "typed" } else { "ty" }), none),
        }
    }

    fn execute(&self) -> Result<ActionResult, AdapterError> {
        let lease = InteractionLease::guarded(Deadline::after(400).unwrap(), ()).unwrap();
        execute_verified_action(
            self,
            &NativeHandle::null(),
            ActionRequest::headless(action(self.kind)),
            &lease,
        )
    }

    fn verified(&self) -> bool {
        let result = self.execute();
        assert_eq!(
            self.sends.load(Ordering::SeqCst),
            1,
            "the action is sent once"
        );
        verdict(&result) == DeliverySemantics::delivered_verified()
    }
}

#[test]
fn every_combination_keeps_the_delivery_lattice_honest() {
    let _clock = crate::wait::deadline::VirtualClock::freeze();
    let mut combinations = 0;
    let mut proven = 0;
    for kind in KINDS {
        for outcome in OUTCOMES {
            for pre in PRES {
                for post in WITNESSES {
                    combinations += 1;
                    let adapter = Recorder::new(kind, outcome, pre, post);
                    let result = adapter.execute();
                    let disposition = verdict(&result);
                    let sends = adapter.sends.load(Ordering::SeqCst);
                    let reads = adapter.reads.load(Ordering::SeqCst);
                    let label = format!("{kind:?}/{outcome:?}/{pre:?}/{post:?}");
                    assert_eq!(sends, 1, "{label}: the action is sent exactly once");
                    if disposition == DeliverySemantics::delivered_verified() {
                        proven += 1;
                        assert!(outcome.wrote(), "{label}: verified without a write");
                        assert_eq!(post, Witness::Matching, "{label}: verified unproven");
                        assert!(result.is_ok(), "{label}: verified and failed");
                    }
                    if disposition == DeliverySemantics::not_delivered() {
                        assert!(!outcome.wrote(), "{label}: a mutation was issued");
                    }
                    if !outcome.wrote() {
                        assert_eq!(
                            disposition,
                            DeliverySemantics::not_delivered(),
                            "{label}: a refusal is not a delivery"
                        );
                        assert_eq!(
                            reads,
                            usize::from(kind == Kind::TypeText),
                            "{label}: a refusal reads no postcondition"
                        );
                    }
                    if outcome == Outcome::Accepted && post == Witness::Unreadable {
                        assert_eq!(
                            disposition,
                            DeliverySemantics::delivered_unverified(),
                            "{label}: an unreadable postcondition is unverified"
                        );
                        if let Err(error) = &result {
                            assert_ne!(
                                error.code,
                                ErrorCode::ActionFailed,
                                "{label}: an unreadable postcondition is not a failure"
                            );
                        }
                    }
                    if outcome == Outcome::Accepted && post == Witness::Mismatching {
                        assert_eq!(
                            disposition,
                            DeliverySemantics::delivered_unverified(),
                            "{label}: a contradiction never verifies"
                        );
                    }
                    if outcome == Outcome::Accepted && post == Witness::StaleRef {
                        assert!(
                            result.is_ok(),
                            "{label}: a replaced target is not a failure"
                        );
                        assert_eq!(
                            disposition,
                            DeliverySemantics::delivered_unverified(),
                            "{label}: a replaced target is unverified"
                        );
                    }
                    if kind == Kind::TypeText && pre == Pre::Unreadable {
                        assert_ne!(
                            disposition,
                            DeliverySemantics::delivered_verified(),
                            "{label}: no before-state, no proof of insertion"
                        );
                    }
                }
            }
        }
    }
    assert_eq!(combinations, 160, "every combination ran");
    assert!(proven >= 4, "only {proven} combinations verified");
}

#[test]
fn verification_requires_both_a_write_and_a_proving_witness() {
    let _clock = crate::wait::deadline::VirtualClock::freeze();
    for kind in KINDS {
        for post in [Witness::Matching, Witness::Mismatching] {
            let accepted = Recorder::new(kind, Outcome::Accepted, Pre::Readable, post);
            let refused = Recorder::new(kind, Outcome::Refused, Pre::Readable, post);
            assert_eq!(
                accepted.verified(),
                post == Witness::Matching,
                "{kind:?}/{post:?}: only a proved change verifies"
            );
            assert!(!refused.verified(), "{kind:?}/{post:?}: a refusal verifies");
        }
    }
}

#[test]
fn an_unreadable_postcondition_never_verifies_and_never_fails() {
    let _clock = crate::wait::deadline::VirtualClock::freeze();
    for kind in KINDS {
        for post in [Witness::Unreadable, Witness::StaleRef] {
            let adapter = Recorder::new(kind, Outcome::Accepted, Pre::Readable, post);
            let result = adapter.execute();
            assert_ne!(verdict(&result), DeliverySemantics::delivered_verified());
            assert_ne!(verdict(&result), DeliverySemantics::not_delivered());
            if let Err(error) = &result {
                assert_ne!(error.code, ErrorCode::ActionFailed, "{kind:?}/{post:?}");
            }
        }
    }
}
