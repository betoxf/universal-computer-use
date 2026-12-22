use serde_json::{Value, json};

/// How a saved ref reached its element. `Replacement` means the adapter
/// reported the retained element object destroyed and the ref re-identified
/// by its capture proof, so the element acted on may be a new instance of the
/// one that was captured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RefLanding {
    Original,
    Replacement,
}

impl RefLanding {
    pub(crate) fn note_in(self, details: &mut Option<Value>) {
        if self != Self::Replacement {
            return;
        }
        let resolution = json!({
            "landed_on": "replacement",
            "proof": "capture",
            "reason": "retained_object_dead",
        });
        match details {
            Some(Value::Object(object)) => {
                object.insert("ref_resolution".into(), resolution);
            }
            Some(other) => {
                let previous = other.take();
                *other = json!({ "ref_resolution": resolution, "details": previous });
            }
            None => *details = Some(json!({ "ref_resolution": resolution })),
        }
    }
}

#[cfg(test)]
#[path = "ref_landing_tests.rs"]
mod tests;
