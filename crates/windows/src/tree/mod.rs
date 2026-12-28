pub mod actions;
pub mod automation;
pub mod chromium;
pub mod descriptor;
pub(crate) mod document_text;
#[cfg(target_os = "windows")]
pub(crate) mod echo_text;
pub(crate) mod effect_witness;
pub(crate) mod hit_test;
pub(crate) mod live_read;
mod live_read_states_complete;
pub(crate) mod minimized;
pub mod name_evidence;
pub(crate) mod observe;
pub(crate) mod observe_integrity;
pub(crate) mod popover_choice;
pub(crate) mod popover_inventory;
pub(crate) mod resolve;
pub mod roles;
pub mod states;
pub(crate) mod surface_inventory;
pub mod surfaces;
pub(crate) mod text_insertion;
pub(crate) mod text_selection;
pub mod walk;

#[cfg(test)]
mod captures;
pub mod element;
pub mod properties;

#[cfg(test)]
mod test_support;

#[cfg(test)]
#[path = "hit_test_scan_tests.rs"]
mod hit_test_scan_tests;
