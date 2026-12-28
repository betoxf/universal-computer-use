//! Inserts echo chunks at the caret the last observation read, sharing the
//! `InsertText` primitive and mutation accounting with the one-shot writer.

use std::ops::Range;

use agent_desktop_core::{AdapterError, DeliverySemantics, ErrorCode};

use super::mutation::WriteReply;
use super::text_write::{LiveText, after_delete, offset, text_error, too_long, unreadable_caret};
use crate::tree::capabilities::text_selection::{CaretAndSelection, LengthUnit, insert_length};

pub(crate) struct ChunkState {
    unit: LengthUnit,
    caret: usize,
    observed: Option<usize>,
    selection: Option<Range<usize>>,
    mutated: bool,
    secure: bool,
}

impl ChunkState {
    pub(crate) fn new(
        caret_and_selection: CaretAndSelection,
        unit: LengthUnit,
        secure: bool,
    ) -> Self {
        let (caret, selections) = caret_and_selection;
        Self {
            unit,
            caret,
            observed: None,
            selection: selections.into_iter().find(|range| range.start < range.end),
            mutated: false,
            secure,
        }
    }

    /// The caret the last observation read, in code points. A short insert
    /// leaves it where the text actually ended, so a tail retry goes in there
    /// instead of after the whole chunk that was submitted.
    pub(crate) fn observe_caret(&mut self, caret: usize) {
        self.observed = Some(caret);
    }

    fn failed(&self, error: AdapterError, chunk: &str) -> AdapterError {
        let error = if self.mutated {
            after_delete(Some(error))
        } else {
            error
        };
        text_error(error, chunk, self.secure)
    }

    pub(crate) fn send(
        &mut self,
        chunk: &str,
        mut delete: impl FnMut((i32, i32)) -> Result<WriteReply, AdapterError>,
        mut insert: impl FnMut((i32, i32), &str) -> Result<WriteReply, AdapterError>,
    ) -> Result<(), AdapterError> {
        if chunk.is_empty() {
            return Ok(());
        }
        if let Some(caret) = self.observed.take() {
            self.caret = caret;
        }
        if let Some(range) = self.selection.take() {
            let bounds = (offset(range.start)?, offset(range.end)?);
            match delete(bounds) {
                Ok(WriteReply::Done) => {
                    self.caret = range.start;
                    self.mutated = true;
                }
                Ok(WriteReply::Absent) => return Err(self.failed(not_delivered(), chunk)),
                Err(error) => return Err(self.failed(error, chunk)),
            }
        }
        let at = (
            offset(self.caret)?,
            insert_length(chunk, self.unit).map_err(too_long)?,
        );
        match insert(at, chunk) {
            Ok(WriteReply::Done) => {
                self.caret += chunk.chars().count();
                self.mutated = true;
                Ok(())
            }
            Ok(WriteReply::Absent) => Err(self.failed(not_delivered(), chunk)),
            Err(error) => Err(self.failed(error, chunk)),
        }
    }
}

pub(crate) struct ChunkWriter<'a> {
    live: LiveText<'a>,
    state: ChunkState,
}

impl<'a> ChunkWriter<'a> {
    pub(crate) fn new(live: LiveText<'a>, secure: bool) -> Result<Self, AdapterError> {
        let caret = live.caret()?.ok_or_else(unreadable_caret)?;
        let unit = live.unit();
        Ok(Self {
            live,
            state: ChunkState::new(caret, unit, secure),
        })
    }

    pub(crate) fn observe_caret(&mut self, caret: usize) {
        self.state.observe_caret(caret);
    }

    pub(crate) fn send(&mut self, chunk: &str) -> Result<(), AdapterError> {
        self.state.send(
            chunk,
            |range| self.live.delete(range),
            |at, text| self.live.insert(at, text),
        )
    }
}

fn not_delivered() -> AdapterError {
    AdapterError::new(ErrorCode::ActionFailed, "The field did not accept the text")
        .with_disposition(DeliverySemantics::not_delivered())
}

#[cfg(test)]
#[path = "text_stream_tests.rs"]
mod tests;
