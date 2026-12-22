use super::*;
use agent_desktop_core::{Deadline, ErrorCode, Rect};
use core_foundation::base::TCFType;
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use std::cell::Cell;

const NUMBER: i64 = 66895;

#[test]
fn an_exact_record_is_at_most_the_named_window() {
    let one = validate_exact_record(7, vec![record(10, 7, "instance-10")])
        .unwrap()
        .unwrap();
    assert_eq!(one.window_number, 7);
    assert!(validate_exact_record(7, Vec::new()).unwrap().is_none());
    let several =
        validate_exact_record(7, vec![record(10, 7, "a"), record(10, 7, "a")]).unwrap_err();
    assert_eq!(several.code, ErrorCode::AppUnresponsive);
    assert_eq!(
        several.details.unwrap()["kind"],
        "exact_window_inventory_source"
    );
    let foreign = validate_exact_record(7, vec![record(10, 8, "a")]).unwrap_err();
    assert_eq!(foreign.code, ErrorCode::AppUnresponsive);
}

#[test]
fn an_unlisted_surface_returns_its_verified_record() {
    let found =
        unlisted_surface_window_record(NUMBER, &[describe(20, true)], deadline(), |_, _| Ok(true))
            .unwrap()
            .unwrap();
    assert_eq!(found.window_number, NUMBER);
    assert!(found.visible);
    assert!(found.process_instance.is_some());
}

#[test]
fn an_offscreen_or_negative_layer_never_reaches_the_probe() {
    let probes = Cell::new(0_u32);
    for (layer, on_screen) in [(101, false), (-1, true), (25, false)] {
        let skipped = unlisted_surface_window_record(
            NUMBER,
            &[describe(layer, on_screen)],
            deadline(),
            |_, _| {
                probes.set(probes.get() + 1);
                Ok(true)
            },
        )
        .unwrap();
        assert!(skipped.is_none());
    }
    assert_eq!(probes.get(), 0);
}

#[test]
fn an_unbacked_surface_is_an_absence() {
    let found =
        unlisted_surface_window_record(NUMBER, &[describe(101, true)], deadline(), |_, _| {
            Ok(false)
        })
        .unwrap();
    assert!(found.is_none());
}

#[test]
fn an_accessibility_failure_propagates() {
    for code in [ErrorCode::AppUnresponsive, ErrorCode::Timeout] {
        let expected = code.clone();
        let error =
            unlisted_surface_window_record(NUMBER, &[describe(101, true)], deadline(), |_, _| {
                Err(AdapterError::new(code.clone(), "probe failed"))
            })
            .unwrap_err();
        assert_eq!(error.code, expected);
    }
}

fn describe(layer: i32, on_screen: bool) -> WindowDictionary {
    let pid = i32::try_from(std::process::id()).expect("test pid fits macOS pid_t");
    let bounds = CFDictionary::from_CFType_pairs(&[
        (CFString::new("X"), CFNumber::from(10_i32).as_CFType()),
        (CFString::new("Y"), CFNumber::from(20_i32).as_CFType()),
        (CFString::new("Width"), CFNumber::from(300_i32).as_CFType()),
        (CFString::new("Height"), CFNumber::from(200_i32).as_CFType()),
    ]);
    CFDictionary::from_CFType_pairs(&[
        (
            CFString::new("kCGWindowLayer"),
            CFNumber::from(layer).as_CFType(),
        ),
        (
            CFString::new("kCGWindowIsOnscreen"),
            CFBoolean::from(on_screen).as_CFType(),
        ),
        (
            CFString::new("kCGWindowNumber"),
            CFNumber::from(66895_i32).as_CFType(),
        ),
        (
            CFString::new("kCGWindowOwnerPID"),
            CFNumber::from(pid).as_CFType(),
        ),
        (
            CFString::new("kCGWindowOwnerName"),
            CFString::new("SurfaceHost").as_CFType(),
        ),
        (
            CFString::new("kCGWindowName"),
            CFString::new("Panel").as_CFType(),
        ),
        (CFString::new("kCGWindowBounds"), bounds.as_CFType()),
    ])
}

fn deadline() -> Deadline {
    Deadline::after(1_000).unwrap()
}

fn record(pid: i32, window_number: i64, process_instance: &str) -> WindowRecord {
    WindowRecord {
        app_name: "Fixture".into(),
        pid,
        title: Some("Window".into()),
        window_number,
        bounds: Rect {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 100.0,
        },
        visible: true,
        process_instance: Some(process_instance.into()),
    }
}
