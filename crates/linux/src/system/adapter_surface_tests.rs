use std::cell::Cell;

use agent_desktop_core::{ErrorCode, SnapshotSurface};

use super::check_surface;

fn working() -> Vec<SnapshotSurface> {
    vec![
        SnapshotSurface::Window,
        SnapshotSurface::Sheet,
        SnapshotSurface::Alert,
        SnapshotSurface::Menu,
        SnapshotSurface::SystemTray,
        SnapshotSurface::ActionCenter,
    ]
}

#[test]
fn a_refused_surface_names_every_surface_that_works_shell_ones_included() {
    let error = check_surface(SnapshotSurface::NotificationCenter, working)
        .expect_err("not a Linux surface");
    assert_eq!(error.code, ErrorCode::InvalidArgs);
    let listed = &error.details.expect("details")["supported_surfaces"];
    assert!(
        listed
            .as_array()
            .expect("a list")
            .iter()
            .any(|name| name == "action-center")
    );
    assert!(
        listed
            .as_array()
            .expect("a list")
            .iter()
            .any(|name| name == "system-tray")
    );
}

#[test]
fn a_working_shell_surface_passes_and_an_app_surface_needs_no_probe() {
    assert!(check_surface(SnapshotSurface::ActionCenter, working).is_ok());
    let probed = Cell::new(false);
    let answer = check_surface(SnapshotSurface::Window, || {
        probed.set(true);
        Vec::new()
    });
    assert!(answer.is_ok());
    assert!(!probed.get());
}
