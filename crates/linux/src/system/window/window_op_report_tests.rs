use super::*;
use agent_desktop_core::{DeliverySemantics, OperationReport, OperationTarget, ProcessIdentity};

fn report(op: &WindowOp) -> OperationReport {
    let target = OperationTarget::Window {
        id: "w-1".into(),
        title: "Doc".into(),
        process: ProcessIdentity::new(7u32, "boot"),
    };
    OperationReport::window_operation(target, op, window_readback(op))
}

#[test]
fn a_restore_stays_unverified_without_a_uniform_readback_scope() {
    assert_eq!(
        report(&WindowOp::Restore).disposition(),
        DeliverySemantics::delivered_unverified()
    );
}

#[test]
fn geometry_names_its_scope_with_the_real_tolerance_in_pixels() {
    for (op, scope) in [
        (WindowOp::Move { x: 1.0, y: 2.0 }, "window_position"),
        (
            WindowOp::Resize {
                width: 3.0,
                height: 4.0,
            },
            "window_size",
        ),
    ] {
        let details = report(&op).result.details.unwrap();
        assert_eq!(details["verification_scope"], scope);
        assert_eq!(details["units"], "pixels");
        assert_eq!(details["tolerance"], f64::from(POSITION_TOLERANCE));
    }
}
