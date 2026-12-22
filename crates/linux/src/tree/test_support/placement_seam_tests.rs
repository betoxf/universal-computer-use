use std::sync::Arc;

use super::atspi_seam::Scene;
use super::atspi_seam::drive;
use super::atspi_seam_tests::with_x11_client;
use super::scripted_tree::{ScriptedApp, ScriptedNode};
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::tree::AtspiElement;
use crate::tree::element::ancestry;
use crate::tree::live_read::live_offscreen::{placement, pointer_placement, transform_placement};
use crate::tree::placement::Placement;
use crate::tree::placement::transform::{Quarter, Transform, Uncalibrated};
use crate::tree::vocabulary::states::{ACTIVE, SHOWING, VISIBLE};

const TITLE: &str = "Document A";

fn app(frame: (i32, i32, i32, i32)) -> ScriptedApp {
    ScriptedApp {
        name: "scripted-app".to_owned(),
        frames: vec![ScriptedNode::frame(TITLE, &[SHOWING, VISIBLE, ACTIVE]).at(frame)],
    }
}

fn x11_caps(scene: &Scene) -> Arc<SessionCapabilities> {
    Arc::new(SessionCapabilities::for_test(
        DesktopTransport::X11Native(scene.variable("AD_SEAM_DISPLAY")),
        None,
    ))
}

fn frame_element(scene: &Scene) -> AtspiElement {
    let mut frame = scene.frame(0, 0);
    frame.set_ancestry(ancestry::of_root(&frame.clone()));
    frame
}

fn reads(scene: &Scene) -> [(&'static str, Placement); 3] {
    let (caps, frame, deadline) = (x11_caps(scene), frame_element(scene), scene.deadline());
    [
        ("placement", placement(&scene.bus, &caps, &frame, deadline)),
        (
            "pointer_placement",
            pointer_placement(&scene.bus, &caps, &frame, deadline),
        ),
        (
            "transform_placement",
            transform_placement(&scene.bus, &caps, &frame, deadline),
        ),
    ]
}

fn scale_of(placed: &Placement) -> Option<Quarter> {
    placed.transform.and_then(|transform| {
        transform
            .calibration()
            .map(|calibration| calibration.scale())
    })
}

#[test]
fn a_frame_the_size_of_its_x11_client_is_measured_at_scale_one_by_every_placement_read() {
    drive(
        "tree::test_support::placement_seam_tests::a_frame_the_size_of_its_x11_client_is_measured_at_scale_one_by_every_placement_read",
        &[app((10, 20, 200, 150))],
        with_x11_client(TITLE),
        |scene: &Scene| {
            for (read, placed) in reads(scene) {
                assert_eq!(scale_of(&placed), Some(Quarter::UNIT), "{read}");
            }
        },
    );
}

#[test]
fn a_frame_two_thirds_the_size_of_its_x11_client_is_measured_at_one_and_a_half() {
    drive(
        "tree::test_support::placement_seam_tests::a_frame_two_thirds_the_size_of_its_x11_client_is_measured_at_one_and_a_half",
        &[app((10, 20, 133, 100))],
        with_x11_client(TITLE),
        |scene: &Scene| {
            for (read, placed) in reads(scene) {
                assert_eq!(scale_of(&placed), Quarter::new(6), "{read}");
            }
        },
    );
}

#[test]
fn a_frame_that_fits_no_quarter_step_of_its_x11_client_is_uncalibrated() {
    drive(
        "tree::test_support::placement_seam_tests::a_frame_that_fits_no_quarter_step_of_its_x11_client_is_uncalibrated",
        &[app((10, 20, 300, 200))],
        with_x11_client(TITLE),
        |scene: &Scene| {
            for (read, placed) in reads(scene) {
                assert_eq!(
                    placed.transform,
                    Some(Transform::Uncalibrated(Uncalibrated::RatioUnmatched)),
                    "{read}"
                );
            }
        },
    );
}
