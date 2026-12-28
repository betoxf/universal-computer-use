//! The keyboard preparation as a reducer over what each step observed: the
//! live `prepare` runs the step it names and hands back the observation, so
//! every decision, and the write each refusal reports, is made here.

use agent_desktop_core::AdapterError;

use super::{Prepared, refused, reply_lost};
use crate::actions::write::mutation::{Corroboration, Fault, Verdict, WriteKind, classify_write};

/// A `GrabFocus` answer: `None` when it answered, or the fault of its error
/// and whether that error was an error reply.
pub(crate) type GrabReply = Option<(Fault, bool)>;

/// Whether the grab moved the focus: `Ok(false)` when the toolkit rejected it
/// the way the `focus` command reads as absent (GTK 4 answers `NotSupported`),
/// a clean refusal for any other error reply, and an uncertain refusal when
/// the reply never came.
pub(crate) fn grab_verdict(reply: GrabReply) -> Result<bool, AdapterError> {
    match reply {
        None => Ok(true),
        Some((fault, _))
            if classify_write(fault, WriteKind::GrabFocus, Corroboration::NotRead)
                == Verdict::Absent =>
        {
            Ok(false)
        }
        Some((Fault::TimedOut, _)) => Err(reply_lost()),
        Some((_, true)) => Err(refused()),
        Some((_, false)) => Err(reply_lost()),
    }
}

/// What a step observed.
pub(crate) enum Seen {
    Focused(bool),
    Grab(Result<bool, AdapterError>),
    Settled(bool),
    Editable(bool),
    Clicked(Result<(), AdapterError>),
}

/// The step to run next, or the preparation's outcome.
pub(crate) enum Next {
    ReadFocus,
    Grab,
    Settle,
    ReadEditable,
    Click,
    Done(Result<Prepared, AdapterError>),
}

/// The writes a preparation has made so far: an accepted grab or a sent click.
/// A rejected grab wrote nothing.
#[derive(Default)]
pub(crate) struct Preparation {
    written: bool,
    clicked: bool,
}

impl Preparation {
    pub(crate) fn see(&mut self, seen: Seen) -> Next {
        match seen {
            Seen::Focused(true) => Next::Done(Ok(Prepared::Untouched)),
            Seen::Focused(false) => Next::Grab,
            Seen::Grab(Ok(true)) => {
                self.written = true;
                Next::Settle
            }
            Seen::Grab(Ok(false)) => Next::ReadEditable,
            Seen::Settled(true) => Next::Done(Ok(self.written())),
            Seen::Settled(false) if !self.clicked => Next::ReadEditable,
            Seen::Editable(true) => Next::Click,
            Seen::Clicked(Ok(())) => {
                self.written = true;
                self.clicked = true;
                Next::Settle
            }
            Seen::Settled(false) | Seen::Editable(false) => self.refuse(refused()),
            Seen::Grab(Err(error)) | Seen::Clicked(Err(error)) => self.refuse(error),
        }
    }

    fn written(&self) -> Prepared {
        match (self.written, self.clicked) {
            (_, true) => Prepared::Clicked,
            (true, false) => Prepared::FocusWritten,
            (false, false) => Prepared::Untouched,
        }
    }

    /// The outcome of a refusal, with the write made so far in its report.
    pub(crate) fn refuse(&self, error: AdapterError) -> Next {
        Next::Done(Err(self.written().account(error)))
    }
}
