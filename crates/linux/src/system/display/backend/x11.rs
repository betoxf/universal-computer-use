use agent_desktop_core::{AdapterError, Deadline, DisplayInfo};

use super::mutter::logical_monitors_within;
use crate::system::display::{decide_x11, finished};
use crate::system::x11::MonitorReader;

/// The X server of an X11 session: RandR monitors, with Mutter's scales where
/// it answers.
pub(super) fn displays(
    display: &str,
    deadline: Deadline,
) -> Result<Option<Vec<DisplayInfo>>, AdapterError> {
    let pending = MonitorReader::of(display).start_read();
    let mutter = logical_monitors_within(deadline);
    let monitors = finished(display, pending.finish(deadline));
    decide_x11(monitors, mutter).map(Some)
}
