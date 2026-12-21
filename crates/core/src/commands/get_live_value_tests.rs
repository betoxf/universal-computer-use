use super::*;

struct LiveValue(Option<String>);

impl ObservationOps for LiveValue {
    fn resolve_element_strict(
        &self,
        _entry: &RefEntry,
        _deadline: crate::Deadline,
    ) -> Result<NativeHandle, AdapterError> {
        Ok(NativeHandle::null())
    }

    fn get_live_value(
        &self,
        _handle: &NativeHandle,
        _deadline: crate::Deadline,
    ) -> Result<Option<String>, AdapterError> {
        Ok(self.0.clone())
    }
    crate::adapter::saved_ref_scope!(nodes: &[
        ("checkbox", Some("Target"), None),
        ("textfield", Some("Target"), None),
    ]);
}

impl ActionOps for LiveValue {}
impl InputOps for LiveValue {}
impl SystemOps for LiveValue {}

#[test]
fn get_value_does_not_resurrect_snapshot_text_when_live_value_is_absent() {
    let _guard = HomeGuard::new();
    let snapshot = save_entry(entry(vec![], Some("old text"), vec![]));
    let mut field = entry(vec![], Some("old text"), vec![]);
    field.identity.role = "textfield".into();
    let field_snapshot = save_entry(field);
    for (live, field_text) in [
        (None, "Target"),
        (Some(String::new()), "Target"),
        (Some("new text".to_string()), "new text"),
    ] {
        let adapter = LiveValue(live.clone());
        assert_eq!(
            get_property(&snapshot, &adapter, GetProperty::Value).unwrap()["value"],
            json!(live)
        );
        assert_eq!(
            get_property(&snapshot, &adapter, GetProperty::Text).unwrap()["value"],
            "Target"
        );
        assert_eq!(
            get_property(&field_snapshot, &adapter, GetProperty::Text).unwrap()["value"],
            field_text
        );
    }
    assert_eq!(
        get_property(
            &snapshot,
            &LiveStateAdapter::without_live_support(),
            GetProperty::Value
        )
        .unwrap()["value"],
        "old text"
    );
}

struct RecordsBudget(std::sync::Mutex<Vec<u64>>);

impl ObservationOps for RecordsBudget {
    fn resolve_element_strict(
        &self,
        _entry: &RefEntry,
        deadline: crate::Deadline,
    ) -> Result<NativeHandle, AdapterError> {
        self.0.lock().unwrap().push(deadline.timeout_ms());
        Ok(NativeHandle::null())
    }

    fn get_live_value(
        &self,
        _handle: &NativeHandle,
        deadline: crate::Deadline,
    ) -> Result<Option<String>, AdapterError> {
        self.0.lock().unwrap().push(deadline.timeout_ms());
        Ok(None)
    }

    fn get_live_state(
        &self,
        _handle: &NativeHandle,
        deadline: crate::Deadline,
    ) -> Result<Option<crate::tree::element_state::ElementState>, AdapterError> {
        self.0.lock().unwrap().push(deadline.timeout_ms());
        Ok(None)
    }
    crate::adapter::saved_ref_scope!(nodes: &[("checkbox", Some("Target"), None)]);
}

impl ActionOps for RecordsBudget {}
impl InputOps for RecordsBudget {}
impl SystemOps for RecordsBudget {}

#[test]
fn get_and_is_spend_the_timeout_ms_they_are_given_and_the_standard_budget_otherwise() {
    let _guard = HomeGuard::new();
    let snapshot = save_entry(entry(vec![], None, vec![]));
    for (given, spent) in [(Some(1_234), 1_234), (None, 5_000)] {
        let adapter = RecordsBudget(Default::default());
        get::execute(
            GetArgs {
                timeout_ms: given,
                ref_id: format!("@{snapshot}:e1"),
                property: GetProperty::Value,
            },
            &adapter,
            &CommandContext::default(),
        )
        .unwrap();
        let seen = adapter.0.lock().unwrap().clone();
        assert!(!seen.is_empty(), "the adapter was never called");
        assert!(
            seen.iter().all(|ms| *ms == spent),
            "get {given:?}: {seen:?}"
        );

        let adapter = RecordsBudget(Default::default());
        execute(
            IsArgs {
                timeout_ms: given,
                ref_id: format!("@{snapshot}:e1"),
                property: IsProperty::Enabled,
            },
            &adapter,
            &CommandContext::default(),
        )
        .unwrap();
        let seen = adapter.0.lock().unwrap().clone();
        assert!(!seen.is_empty(), "the adapter was never called");
        assert!(seen.iter().all(|ms| *ms == spent), "is {given:?}: {seen:?}");
    }
}
