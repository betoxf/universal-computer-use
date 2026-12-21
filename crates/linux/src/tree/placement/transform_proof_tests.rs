//! Safety property, stated before the fix: a point is never delivered through
//! a transform from another epoch or through an uncalibrated transform, and a
//! measured scale is the true scale or nothing.
//!
//! The input space is small and finite, so every case is enumerated:
//! quarter steps 4..=16, four window sizes, five origins, two decorations,
//! two shadows and both spaces.
//!
//! Pre-fix counterexample: the integer `frame_scale` answered 1 for a Qt
//! client of 600x450 under a frame of 400x300 (P3-4, true scale 1.5).

use super::*;
use crate::tree::test_support::helpers::{rect, x11_client};

const SIZES: [(i32, i32); 4] = [(1, 1), (7, 7), (200, 150), (400, 300)];
const ORIGINS: [i32; 5] = [-1920, 0, 1, 280, 32767];
const DECORATIONS: [(i32, i32); 2] = [(0, 0), (2, 11)];
const SHADOWS: [(i32, i32, i32, i32); 2] = [(0, 0, 0, 0), (17, 5, 17, 29)];

fn client(bounds: Extents, shadow: (i32, i32, i32, i32)) -> X11Client {
    X11Client {
        pid: Some(1),
        bounds: Some(bounds),
        shadow,
        ..x11_client(5)
    }
}

fn device(logical: i32, steps: u8) -> i32 {
    i32::try_from(i64::from(logical) * i64::from(steps) / 4).expect("fits")
}

fn measure_case(
    space: Space,
    steps: u8,
    size: (i32, i32),
    decoration: (i32, i32),
    shadow: (i32, i32, i32, i32),
    origin: i32,
) -> Transform {
    let visible = (device(size.0, steps), device(size.1, steps));
    let shadow_device = (
        device(shadow.0, steps),
        device(shadow.1, steps),
        device(shadow.2, steps),
        device(shadow.3, steps),
    );
    let (client_shadow, client_origin) = match space {
        Space::Screen => (shadow_device, device(origin, steps)),
        Space::Window => (shadow, origin),
    };
    let bounds = rect(
        client_origin,
        client_origin,
        visible.0 + client_shadow.0 + client_shadow.2,
        visible.1 + client_shadow.1 + client_shadow.3,
    );
    let frame = match space {
        Space::Screen => rect(
            origin,
            origin,
            size.0 + decoration.0 + shadow.0 + shadow.2,
            size.1 + decoration.1 + shadow.1 + shadow.3,
        ),
        Space::Window => rect(0, 0, size.0, size.1),
    };
    let correlation = X11Read::Ready(NativeCorrelation::UniqueBijection(5));
    measure(MeasureInput {
        generation: 1,
        transport: SurfaceTransport::X11Native,
        correlation: &correlation,
        clients: &[client(bounds, client_shadow)],
        frame: Some(frame),
        space,
    })
}

#[test]
fn a_measured_scale_is_the_true_scale_or_nothing_for_every_case() {
    let mut calibrated = 0;
    let mut refused = 0;
    for steps in 4..=16u8 {
        for size in SIZES {
            for decoration in DECORATIONS {
                for shadow in SHADOWS {
                    for origin in ORIGINS {
                        for space in [Space::Screen, Space::Window] {
                            let case = (steps, size, decoration, shadow, origin, space);
                            match measure_case(space, steps, size, decoration, shadow, origin) {
                                Transform::Calibrated(calibration) => {
                                    calibrated += 1;
                                    assert_eq!(
                                        calibration.scale(),
                                        Quarter::new(steps).expect("a step"),
                                        "a wrong scale was calibrated for {case:?}"
                                    );
                                }
                                Transform::Uncalibrated(_) => refused += 1,
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(calibrated > 1_000, "{calibrated} calibrated");
    assert!(refused > 1_000, "{refused} refused");
}

#[test]
fn a_large_undecorated_window_is_calibrated_at_every_step_in_both_spaces() {
    for steps in 4..=16u8 {
        for space in [Space::Screen, Space::Window] {
            let transform = measure_case(space, steps, (400, 300), (0, 0), (0, 0, 0, 0), 280);
            let calibration = transform.calibration().expect("calibrated");
            assert_eq!(calibration.scale(), Quarter::new(steps).expect("a step"));
        }
    }
}

#[test]
fn every_device_pixel_of_a_device_rectangle_maps_into_its_logical_rectangle() {
    for steps in 4..=16u8 {
        for space in [Space::Screen, Space::Window] {
            for origin in [(0, 0), (-1920, 7), (280, 32)] {
                let calibration = Calibration::for_test(steps, origin, space);
                for x in [-3, 0, 5] {
                    for width in [0, 1, 3, 10] {
                        let logical = rect(x, x + 1, width, width + 1);
                        let Some(device) = calibration.to_device(logical) else {
                            panic!("{steps} {origin:?} {logical:?} has no device rectangle");
                        };
                        for px in device.x..device.x + device.width {
                            for py in device.y..device.y + device.height {
                                let (lx, ly) = calibration.to_logical((px, py)).expect("maps");
                                assert!(
                                    lx >= logical.x
                                        && lx < logical.x + logical.width
                                        && ly >= logical.y
                                        && ly < logical.y + logical.height,
                                    "pixel {px},{py} of {logical:?} at {steps} maps to {lx},{ly}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn overflow_and_the_int32_min_sentinel_give_no_rectangle() {
    for steps in 4..=16u8 {
        let calibration = Calibration::for_test(steps, (i32::MAX, i32::MAX), Space::Window);
        assert_eq!(calibration.to_device(rect(1, 1, 1, 1)), None);
        assert_eq!(calibration.to_logical((i32::MIN, i32::MIN)), None);
        let screen = Calibration::for_test(steps, (0, 0), Space::Screen);
        assert_eq!(screen.to_device(rect(i32::MIN, 0, 5, 5)), None);
        assert_eq!(screen.to_device(rect(0, i32::MIN, 5, 5)), None);
        assert_eq!(screen.to_device(rect(i32::MAX, 0, 5, 5)), None);
    }
}

fn epoch_of(generation: u64, bounds: Extents, frame: Extents) -> Transform {
    let correlation = X11Read::Ready(NativeCorrelation::UniqueBijection(5));
    measure(MeasureInput {
        generation,
        transport: SurfaceTransport::X11Native,
        correlation: &correlation,
        clients: &[client(bounds, (0, 0, 0, 0))],
        frame: Some(frame),
        space: Space::Screen,
    })
}

#[test]
fn a_transform_certifies_only_the_epoch_it_was_measured_from() {
    let frames = [rect(0, 0, 400, 300), rect(1, 0, 400, 300)];
    let clients = [rect(0, 0, 400, 300), rect(1, 0, 400, 300)];
    let mut transforms = Vec::new();
    for generation in [1, 2] {
        for frame in frames {
            for bounds in clients {
                transforms.push(epoch_of(generation, bounds, frame));
            }
        }
    }
    transforms.push(Transform::Uncalibrated(Uncalibrated::NoNativeEvidence));
    let calibrated: Vec<&Transform> = transforms
        .iter()
        .filter(|transform| transform.calibration().is_some())
        .collect();
    assert_eq!(calibrated.len(), 8);
    for held in &transforms {
        for fresh in &calibrated {
            let fresh = fresh.calibration().expect("calibrated").epoch();
            let certified = held.calibrated_for(&fresh).is_some();
            let same = held
                .calibration()
                .is_some_and(|calibration| calibration.epoch() == fresh);
            assert_eq!(certified, same);
        }
    }
    let distinct = calibrated
        .iter()
        .enumerate()
        .filter(|(index, left)| {
            calibrated[..*index].iter().all(|right| {
                left.calibration().expect("calibrated").epoch()
                    != right.calibration().expect("calibrated").epoch()
            })
        })
        .count();
    assert_eq!(
        distinct, 8,
        "generation, frame and client each change the epoch"
    );
}
