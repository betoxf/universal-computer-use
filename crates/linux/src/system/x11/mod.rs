mod bounded;
pub(crate) mod capture;
pub(crate) mod control;
pub(crate) mod identity;
mod monitor;
pub(crate) mod popup_owner;
pub(crate) mod popups;
pub(crate) mod protocol;
pub(in crate::system) mod reader;
mod reader_pool;
pub(crate) mod stacking;

pub(crate) use bounded::{PendingRead, connect, start};
pub(crate) use identity::{ClientList, X11Client, X11Evidence};
pub(crate) use monitor::{MonitorFault, MonitorReader, X11Monitor, fault_of_connect};
pub(crate) use protocol::{FrameExtents, FrameFacts, PopupWindow};
pub(crate) use reader::{DisplayReader, X11Read};
#[cfg(test)]
#[path = "seam_tests.rs"]
pub(crate) mod seam;
