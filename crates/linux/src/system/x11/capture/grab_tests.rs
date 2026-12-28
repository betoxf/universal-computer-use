use std::time::Duration;

use agent_desktop_core::Deadline;

use super::*;
use crate::system::display::session_capabilities::DisplayCause;

fn deadline(ms: u64) -> Deadline {
    Deadline::from_duration(Duration::from_millis(ms)).unwrap()
}

#[test]
fn unreachable_denied_and_a_missed_deadline_are_three_distinct_errors() {
    let unreachable =
        bounded::<Result<(), GrabError>>(deadline(2_000), Err(GrabError::Timeout), || {
            Err(GrabError::Fault(MonitorFault::Unreachable(":9".to_owned())))
        });
    let denied = bounded::<Result<(), GrabError>>(deadline(2_000), Err(GrabError::Timeout), || {
        Err(GrabError::Fault(MonitorFault::Denied("no".to_owned())))
    });
    let late = bounded::<Result<(), GrabError>>(deadline(30), Err(GrabError::Timeout), || {
        std::thread::sleep(Duration::from_millis(600));
        Ok(())
    });
    assert_eq!(
        unreachable,
        Err(GrabError::Fault(MonitorFault::Unreachable(":9".to_owned())))
    );
    assert_eq!(
        denied,
        Err(GrabError::Fault(MonitorFault::Denied("no".to_owned())))
    );
    assert_eq!(late, Err(GrabError::Timeout));
}

fn caps(desktop: DesktopTransport) -> SessionCapabilities {
    SessionCapabilities::for_test(desktop, None)
}

#[test]
fn only_an_x11_session_names_a_display() {
    assert_eq!(
        display_of(&caps(DesktopTransport::X11Native(":5".to_owned()))),
        Ok(":5".to_owned())
    );
    assert!(matches!(
        display_of(&caps(DesktopTransport::Wayland("/run/w".into()))),
        Err(GrabError::Fault(MonitorFault::Unreachable(_)))
    ));
    assert!(matches!(
        display_of(&caps(DesktopTransport::BusOnly(DisplayCause::Missing {
            address: String::new(),
        }))),
        Err(GrabError::Fault(MonitorFault::Unreachable(_)))
    ));
}
