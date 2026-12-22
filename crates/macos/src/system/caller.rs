//! What this build leaves to the program that runs it.
//!
//! An engine that runs on its own protects the user's session itself. Headless,
//! it refuses an action that would show a menu or open a dialog, it watches the
//! front window beside an action to give it back, and it refuses a shortcut no
//! menu of a background application would answer. UCU does that work for the
//! engine it installs: its helper keeps the user's front window, its
//! applications mostly sit on a display nobody looks at, and it runs a
//! shortcut's menu command itself before it asks for the keys. It also looks
//! for a name in what a snapshot holds, where another caller asks `find`. The
//! `ucu` feature builds the engine for it.

/// Whether the caller keeps the user's front window, so an action may show a
/// menu or a dialog and no front guard runs beside it.
pub(crate) const KEEPS_FRONT: bool = cfg!(feature = "ucu");

/// Whether the caller runs the menu command of a shortcut itself, so a chord
/// that gets here is for the focused element. A text view takes `ctrl` and
/// `alt` chords also while its application is in the background.
pub(crate) const RUNS_MENU_SHORTCUTS: bool = cfg!(feature = "ucu");

/// Whether the caller searches a snapshot for a row by its name, wherever the
/// row is in its list. A list is then read whole while that fits in one
/// snapshot, and only a longer one as far as it shows.
pub(crate) const SEARCHES_SNAPSHOTS: bool = cfg!(feature = "ucu");

#[cfg(all(test, feature = "ucu"))]
#[path = "caller_tests.rs"]
mod tests;
