//! The X11 cursor renderer: one long-lived process per display and state
//! root that owns every cursor and caret window. A command sends it a
//! control and it answers once the server has drawn; when the renderer ends,
//! by any signal, its windows end with it.
pub(crate) mod client;
pub(crate) mod endpoint;
pub(crate) mod lifecycle;
pub(crate) mod process;
pub(crate) mod serve;
pub(crate) mod stage;
pub(crate) mod watch;
