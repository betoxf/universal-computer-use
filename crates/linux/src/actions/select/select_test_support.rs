use std::cell::RefCell;

use agent_desktop_core::{ActionStep, AdapterError, DeliverySemantics, ErrorCode};

use super::select_route::Pointer;
use crate::tree::AtspiElement;

#[derive(Default)]
pub(super) struct RecordingPointer {
    pub(super) clicked: RefCell<Vec<String>>,
    refuse: bool,
}

impl RecordingPointer {
    pub(super) fn refusing() -> Self {
        Self {
            refuse: true,
            ..Self::default()
        }
    }

    pub(super) fn clicks(&self) -> usize {
        self.clicked.borrow().len()
    }
}

impl Pointer for RecordingPointer {
    fn click(&self, element: &AtspiElement) -> Result<Vec<ActionStep>, AdapterError> {
        self.clicked.borrow_mut().push(element.path().to_owned());
        if self.refuse {
            return Err(AdapterError::new(ErrorCode::ActionFailed, "refused")
                .with_disposition(DeliverySemantics::not_delivered()));
        }
        Ok(vec![ActionStep::succeeded("XTEST.click")])
    }

    fn escape(&self) -> Result<Vec<ActionStep>, AdapterError> {
        Ok(Vec::new())
    }
}

pub(super) fn row() -> AtspiElement {
    AtspiElement::new(":1.2", "/row", 7)
}
