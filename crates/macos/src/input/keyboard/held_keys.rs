use agent_desktop_core::AdapterError;

pub(crate) trait KeySink {
    type Event;

    fn post(&mut self, event: &Self::Event) -> Result<(), AdapterError>;

    fn settle(&mut self);
}

/// Tracks every key this press has put down so that no exit path can leave one
/// held. `press` posts a key-down and only then records its key-up. `release_all`
/// posts the recorded key-ups in reverse order, settling between them, and keeps
/// going when a post fails so one bad release cannot strand the others. It
/// drains the record, so a second call and the `Drop` that follows send nothing.
pub(crate) struct HeldKeys<S: KeySink> {
    sink: S,
    pending_ups: Vec<S::Event>,
}

impl<S: KeySink> HeldKeys<S> {
    pub(crate) fn new(sink: S) -> Self {
        Self {
            sink,
            pending_ups: Vec::new(),
        }
    }

    pub(crate) fn press(&mut self, down: &S::Event, up: S::Event) -> Result<(), AdapterError> {
        self.sink.post(down)?;
        self.pending_ups.push(up);
        Ok(())
    }

    pub(crate) fn release_all(&mut self) -> Result<(), AdapterError> {
        let mut first_error = None;
        for (index, up) in std::mem::take(&mut self.pending_ups)
            .into_iter()
            .rev()
            .enumerate()
        {
            if index > 0 {
                self.sink.settle();
            }
            if let Err(error) = self.sink.post(&up) {
                first_error.get_or_insert(error);
            }
        }
        first_error.map_or(Ok(()), Err)
    }
}

impl<S: KeySink> Drop for HeldKeys<S> {
    fn drop(&mut self) {
        let _ = self.release_all();
    }
}

#[cfg(test)]
#[path = "held_keys_tests.rs"]
mod tests;
