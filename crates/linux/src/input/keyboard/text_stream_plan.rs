//! Plans each echo chunk against one keymap and one set of spare-key
//! assignments, so a chunk boundary neither re-reads the layout nor touches the
//! spares the next chunk still needs. Restoration belongs to the release guard.

use agent_desktop_core::{AdapterError, DeliverySemantics, ErrorCode, Modifier};

use super::keymap::Keymap;
use super::text_plan::{Assignments, Typing, chunk_plan, classify, refusal, remap_for};
use crate::input::plan::Plan;

pub(crate) struct TextStream {
    map: Keymap,
    assignments: Option<Assignments>,
}

impl TextStream {
    /// Validates the whole payload once, so controls, missing Shift, and a
    /// layout without spare keys are refused before the first chunk is sent.
    /// A CRLF pair is a single Return and is not a control to refuse.
    pub(crate) fn new(map: Keymap, text: &str) -> Result<Self, AdapterError> {
        if !text.is_empty() {
            map.ensure_text_state()?;
        }
        let normalized = text.replace("\r\n", "\n");
        let controls: Vec<char> = normalized
            .chars()
            .filter(|character| character.is_control() && *character != '\n')
            .collect();
        if !controls.is_empty() {
            return Err(refusal(&controls));
        }
        let typings: Vec<Typing> = normalized
            .chars()
            .map(|character| classify(&map, character))
            .collect();
        let needs_shift = typings
            .iter()
            .any(|typing| matches!(typing, Typing::Mapped(lookup) if lookup.shift));
        if needs_shift && map.modifier_code(&Modifier::Shift).is_none() {
            return Err(AdapterError::new(
                ErrorCode::ActionNotSupported,
                "The keyboard has no Shift key to type this text",
            )
            .with_details(serde_json::json!({ "physical_delivery_started": false }))
            .with_disposition(DeliverySemantics::not_delivered()));
        }
        let unmapped: Vec<char> = typings
            .iter()
            .filter_map(|typing| match typing {
                Typing::Unmapped(character) => Some(*character),
                Typing::Mapped(_) => None,
            })
            .collect();
        let assignments = (!unmapped.is_empty())
            .then(|| remap_for(&map, &unmapped))
            .transpose()?
            .map(Assignments::new);
        Ok(Self { map, assignments })
    }

    pub(crate) fn plan(&mut self, chunk: &str) -> Result<Plan, AdapterError> {
        let normalized = chunk.replace("\r\n", "\n");
        let typings: Vec<Typing> = normalized
            .chars()
            .map(|character| classify(&self.map, character))
            .collect();
        chunk_plan(&self.map, &typings, self.assignments.as_mut(), false)
    }
}

#[cfg(test)]
#[path = "text_stream_plan_tests.rs"]
mod tests;
