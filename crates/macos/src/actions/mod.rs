pub(crate) mod activation_effect;
#[cfg(target_os = "macos")]
mod activation_sheet;
mod adapter;
pub(crate) mod ax_helpers;
#[cfg(target_os = "macos")]
pub(crate) mod ax_mutation;
pub(crate) mod ax_perform;
#[cfg(target_os = "macos")]
pub(crate) mod background_click;
pub(crate) mod background_effect;
mod background_keyboard;
mod cell_editor;
pub(crate) mod cell_read_back;
pub(crate) mod cell_write_failure;
pub(crate) mod chain;
pub(crate) mod delivery_tracker;
pub(crate) mod dispatch;
pub(crate) mod echo_typing;
pub(crate) mod effect_witness;
pub(crate) mod extras;
mod native_menu;
pub(crate) mod owned_menu;
pub(crate) mod physical_click;
mod physical_keyboard;
mod physical_target;
pub(crate) mod post_state;
pub(crate) mod scroll;
pub(crate) mod scroll_into_view;
mod scroll_read;
pub(crate) mod select;
pub(crate) mod toggle_state;
pub(crate) mod type_text;
#[cfg(target_os = "macos")]
pub(crate) mod window_click;
#[cfg(target_os = "macos")]
mod window_click_policy;

pub(crate) use delivery_tracker::DeliveryTracker;
pub(crate) use dispatch::perform_action;
