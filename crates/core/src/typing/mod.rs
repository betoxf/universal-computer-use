//! Echo-paced typing: split text into chunks, read the field after each chunk,
//! and decide from what landed whether to send the next chunk.

mod chunks;
mod details;
mod driver;
mod echo_classify;
mod echo_observation;
mod echo_typing;

pub(crate) use chunks::keystroke_units;
pub use details::{EchoStatus, TypingDetails};
pub use driver::{EchoTransport, execute};
pub use echo_observation::{FieldObservation, FieldSnapshot};
pub use echo_typing::{TypingEvidence, TypingReport};
