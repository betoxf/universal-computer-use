//! The compositor display sources: every way this adapter reads the display
//! list from a session's compositor. A source answers `Ok(None)` when it
//! cannot answer at run time; `select` walks the sources of the session and
//! takes the first answer. Adding a source is one file and one line in
//! `select::displays`. No module outside this one names a concrete source,
//! and this module never reaches the cursor overlay.
pub(crate) mod mutter;
mod select;
mod wayland_output;
mod x11;

pub(crate) use mutter::LogicalMonitor;
pub(crate) use select::{displays, wayland_displays};
