use super::*;
use crate::tree::test_support::helpers::{rect, x11_client};

fn client(id: u32, bounds: Extents, shadow: (i32, i32, i32, i32)) -> X11Client {
    X11Client {
        pid: Some(1),
        bounds: Some(bounds),
        shadow,
        ..x11_client(id)
    }
}

fn unique(id: u32) -> X11Read<NativeCorrelation> {
    X11Read::Ready(NativeCorrelation::UniqueBijection(id))
}

fn measured(
    space: Space,
    frame: Extents,
    correlation: &X11Read<NativeCorrelation>,
    clients: &[X11Client],
) -> Transform {
    measure(MeasureInput {
        generation: 1,
        transport: SurfaceTransport::X11Native,
        correlation,
        clients,
        frame: Some(frame),
        space,
    })
}

fn calibrated(transform: Transform) -> Calibration {
    *transform.calibration().expect("a calibrated transform")
}

#[test]
fn a_gtk3_client_at_scale_two_under_a_decorated_frame_calibrates_at_eight_quarters() {
    let clients = [X11Client {
        extents: Some(crate::system::x11::FrameExtents {
            left: 2,
            right: 2,
            top: 40,
            bottom: 4,
        }),
        ..client(7, rect(200, 100, 800, 600), (0, 0, 0, 0))
    }];
    let transform = measured(Space::Screen, rect(99, 30, 402, 322), &unique(7), &clients);
    let calibration = calibrated(transform);
    assert_eq!(
        calibration.scale().scale_rect(rect(1, 1, 1, 1)).unwrap().x,
        2
    );
    assert_eq!(
        calibration.to_device(rect(130, 80, 40, 20)),
        Some(rect(260, 160, 80, 40))
    );
    assert_eq!(calibration.to_logical((960, 468)), Some((480, 234)));
}

#[test]
fn a_qt_client_at_one_and_a_half_calibrates_where_the_integer_rule_answered_one() {
    let clients = [client(9, rect(660, 324, 600, 450), (0, 0, 0, 0))];
    let transform = measured(
        Space::Screen,
        rect(440, 216, 400, 300),
        &unique(9),
        &clients,
    );
    let calibration = calibrated(transform);
    assert_eq!(calibration.to_logical((960, 489)), Some((640, 326)));
    assert_eq!(
        calibration.to_device(rect(440, 216, 400, 300)),
        Some(rect(660, 324, 600, 450))
    );
}

#[test]
fn a_client_outside_the_scaled_frame_is_not_calibrated() {
    let clients = [client(9, rect(700, 100, 600, 450), (0, 0, 0, 0))];
    assert_eq!(
        measured(Space::Screen, rect(0, 0, 400, 300), &unique(9), &clients),
        Transform::Uncalibrated(Uncalibrated::OriginDisagrees)
    );
}

#[test]
fn a_ratio_that_differs_between_the_axes_is_not_calibrated() {
    let clients = [client(9, rect(0, 0, 600, 600), (0, 0, 0, 0))];
    assert_eq!(
        measured(Space::Screen, rect(0, 0, 400, 300), &unique(9), &clients),
        Transform::Uncalibrated(Uncalibrated::RatioUnmatched)
    );
}

#[test]
fn candidates_that_disagree_on_the_scale_are_not_calibrated() {
    let clients = [
        client(1, rect(0, 0, 400, 300), (0, 0, 0, 0)),
        client(2, rect(0, 0, 800, 600), (0, 0, 0, 0)),
    ];
    let twins = X11Read::Ready(NativeCorrelation::Ambiguous(vec![1, 2]));
    assert_eq!(
        measured(Space::Screen, rect(0, 0, 400, 300), &twins, &clients),
        Transform::Uncalibrated(Uncalibrated::RatioUnmatched)
    );
    let agreeing = [
        clients[0].clone(),
        client(3, rect(0, 0, 400, 300), (0, 0, 0, 0)),
    ];
    let same = X11Read::Ready(NativeCorrelation::Ambiguous(vec![1, 3]));
    assert!(
        measured(Space::Screen, rect(0, 0, 400, 300), &same, &agreeing)
            .calibration()
            .is_some()
    );
}

#[test]
fn a_window_space_toolkit_needs_its_one_client_and_reads_the_shadow_it_publishes() {
    let shadow = (17, 5, 17, 29);
    let clients = [client(4, rect(100, 200, 434, 334), shadow)];
    let calibration = calibrated(measured(
        Space::Window,
        rect(0, 0, 400, 300),
        &unique(4),
        &clients,
    ));
    assert_eq!(
        calibration.to_device(rect(10, 10, 5, 5)),
        Some(rect(127, 215, 5, 5))
    );
    let bare = [client(4, rect(100, 200, 400, 300), (0, 0, 0, 0))];
    let calibration = calibrated(measured(
        Space::Window,
        rect(0, 0, 400, 300),
        &unique(4),
        &bare,
    ));
    assert_eq!(
        calibration.to_device(rect(10, 10, 5, 5)),
        Some(rect(110, 210, 5, 5))
    );
    let twins = X11Read::Ready(NativeCorrelation::Ambiguous(vec![4]));
    assert_eq!(
        measured(Space::Window, rect(0, 0, 400, 300), &twins, &bare),
        Transform::Uncalibrated(Uncalibrated::NoUniqueClient)
    );
}

#[test]
fn a_native_wayland_surface_and_a_missing_x_read_have_no_calibration() {
    let clients = [client(4, rect(0, 0, 400, 300), (0, 0, 0, 0))];
    let correlation = unique(4);
    let wayland = measure(MeasureInput {
        generation: 1,
        transport: SurfaceTransport::WaylandNative,
        correlation: &correlation,
        clients: &clients,
        frame: Some(rect(0, 0, 400, 300)),
        space: Space::Screen,
    });
    assert_eq!(
        wayland,
        Transform::Uncalibrated(Uncalibrated::NoWindowOrigin)
    );
    for missing in [X11Read::NotX11, X11Read::NoManager, X11Read::Unavailable] {
        assert_eq!(
            measured(Space::Screen, rect(0, 0, 400, 300), &missing, &clients),
            Transform::Uncalibrated(Uncalibrated::NoNativeEvidence)
        );
    }
}

#[test]
fn measure_has_one_caller() {
    fn walk(dir: &std::path::Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).expect("source directory") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                walk(&path, found);
                continue;
            }
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            if !name.ends_with(".rs") || name.contains("transform") {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("source file");
            if text.contains("measure(MeasureInput") {
                found.push(name.to_owned());
            }
        }
    }
    let mut found = Vec::new();
    walk(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut found,
    );
    assert_eq!(found, ["surface_state.rs"]);
}

#[test]
fn a_hit_test_scale_is_given_only_for_the_epoch_the_point_was_aimed_through() {
    let before = [client(7, rect(200, 100, 800, 600), (0, 0, 0, 0))];
    let after = [client(7, rect(201, 100, 800, 600), (0, 0, 0, 0))];
    let frame = rect(100, 50, 402, 311);
    let aimed = measured(Space::Screen, frame, &unique(7), &before);
    let moved = measured(Space::Screen, frame, &unique(7), &after);
    let epoch = aimed.calibration().expect("calibrated").epoch();
    assert_eq!(aimed.scale_in(Some(&epoch)), Quarter::new(8));
    assert_eq!(moved.scale_in(Some(&epoch)), None);
    assert_eq!(moved.scale_in(None), Quarter::new(8));
}
