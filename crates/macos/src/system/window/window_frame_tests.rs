use super::*;

fn sample_window() -> WindowInfo {
    WindowInfo {
        id: "w-1".into(),
        title: "Editor".into(),
        app: "FixtureApp".into(),
        pid: agent_desktop_core::ProcessId::new(42),
        process_instance: Some("inst-1".into()),
        bounds: None,
        state: Default::default(),
    }
}

fn rect(width: f64, height: f64) -> Rect {
    Rect {
        x: 10.0,
        y: 20.0,
        width,
        height,
    }
}

#[test]
fn clamped_restore_keeps_the_saved_frame_and_reports_size_held() {
    let mut forgot = false;
    let held = rect(900.0, 600.0);
    let report = finish_frame_restore(
        &sample_window(),
        rect(1200.0, 800.0),
        Some((GeometryAxis::Size, held)),
        || {
            forgot = true;
            Ok(())
        },
    )
    .expect("clamped restore report");

    assert!(!forgot);
    assert_eq!(
        report.result.disposition(),
        DeliverySemantics::delivered_unverified()
    );
    let details = report.result.details.expect("clamped details");
    assert_eq!(details["size_held"], true);
    assert_eq!(details["observed_size"]["width"], 900.0);
    assert_eq!(details["observed_size"]["height"], 600.0);
}

#[test]
fn reached_restore_forgets_the_saved_frame_and_reports_verified_delivery() {
    let mut forgot = false;
    let report = finish_frame_restore(&sample_window(), rect(1200.0, 800.0), None, || {
        forgot = true;
        Ok(())
    })
    .expect("verified restore report");

    assert!(forgot);
    assert_eq!(
        report.result.disposition(),
        DeliverySemantics::delivered_verified()
    );
}

#[test]
fn a_move_the_system_held_reports_where_the_window_stopped() {
    let held = rect(900.0, 600.0);
    let op = WindowOp::Move { x: 5000.0, y: 20.0 };
    let report =
        held_report(&sample_window(), &op, GeometryAxis::of(&op), held).expect("held move report");

    assert_eq!(
        report.result.disposition(),
        DeliverySemantics::delivered_unverified()
    );
    let details = report.result.details.expect("held details");
    assert_eq!(details["verification_scope"], "window_position");
    assert_eq!(details["position_held"], true);
    assert_eq!(details["observed_position"]["x"], 10.0);
    assert_eq!(details["observed_position"]["y"], 20.0);
    assert!(details.get("size_held").is_none());
}

#[test]
fn a_clamped_restore_position_keeps_the_saved_frame() {
    let mut forgot = false;
    let report = finish_frame_restore(
        &sample_window(),
        rect(1200.0, 800.0),
        Some((GeometryAxis::Position, rect(900.0, 600.0))),
        || {
            forgot = true;
            Ok(())
        },
    )
    .expect("held restore report");

    assert!(!forgot);
    let details = report.result.details.expect("held details");
    assert_eq!(details["position_held"], true);
}

#[test]
fn a_restore_reports_the_position_the_system_held_before_the_size() {
    let placed = Some(rect(900.0, 600.0));
    let sized = Some(rect(800.0, 500.0));

    assert_eq!(first_held(None, None), None);
    assert_eq!(
        first_held(placed, None),
        Some((GeometryAxis::Position, rect(900.0, 600.0)))
    );
    assert_eq!(
        first_held(None, sized),
        Some((GeometryAxis::Size, rect(800.0, 500.0)))
    );
    assert_eq!(
        first_held(placed, sized),
        Some((GeometryAxis::Position, rect(900.0, 600.0)))
    );
}
