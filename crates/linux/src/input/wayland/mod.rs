mod compositor_owner;
pub(crate) mod desktop_error;
pub(crate) mod edge_plan;
pub(crate) mod edge_report;
pub(crate) mod edge_send;
pub(crate) mod edge_stream;
pub(crate) mod eis;
pub(crate) mod eis_keymap;
pub(crate) mod eis_link;
pub(crate) mod eis_session;
pub(crate) mod eis_sink;
pub(crate) mod eis_transport;
pub(crate) mod eis_wire;
pub(crate) mod layout;
pub(crate) mod pointer_gesture;
pub(crate) mod pointer_map;
pub(crate) mod pointer_send;
pub(crate) mod pointer_virtual;
pub(crate) mod remote_desktop;
pub(crate) mod sink;
pub(crate) mod virtual_devices;
pub(crate) mod virtual_keymap;
pub(crate) mod virtual_seat;

#[cfg(test)]
pub(crate) mod eis_peer;
#[cfg(test)]
mod mutter_peer;
