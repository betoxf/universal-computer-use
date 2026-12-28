use std::time::Duration;

use agent_desktop_core::{
    AdapterError, Deadline, DeliverySemantics, DisplayInfo, ErrorCode, MouseButton, MouseEvent,
    Point,
};

use super::edge_send::{Batch, send_pointer};
use super::sink::{Edge, PointerTarget, SinkKind};
use crate::input::deliver::{Delivery, Gate};
use crate::input::physical::shell_aim::display_under;

const SETTLE_PAUSE: Duration = Duration::from_millis(150);
const PRESS_PAUSE: Duration = Duration::from_millis(60);
const BTN_LEFT: u32 = 272;
const BTN_RIGHT: u32 = 273;
const BTN_MIDDLE: u32 = 274;

pub(crate) fn monitor_under(point: &Point, displays: &[DisplayInfo]) -> Option<(String, Point)> {
    let display = display_under(point, displays)?;
    let connector = display.id.split('+').next().unwrap_or_default().to_owned();
    Some((
        connector,
        Point {
            x: point.x - display.bounds.x,
            y: point.y - display.bounds.y,
        },
    ))
}

fn button_code(button: &MouseButton) -> u32 {
    match button {
        MouseButton::Left => BTN_LEFT,
        MouseButton::Right => BTN_RIGHT,
        MouseButton::Middle => BTN_MIDDLE,
    }
}

/// The edges of one shell click: the motion and a round trip, the press, then
/// the release. The driver gates before the motion and before the press.
pub(crate) fn click_edges(output: &str, local: &Point, button: &MouseButton) -> Vec<Batch> {
    let code = button_code(button);
    let button_edge = |down| vec![Edge::Button { code, down }];
    vec![
        Batch::of(
            vec![
                Edge::MotionAbsolute {
                    output: output.to_owned(),
                    x: local.x,
                    y: local.y,
                },
                Edge::Sync,
            ],
            SETTLE_PAUSE,
        ),
        Batch::of(button_edge(true), PRESS_PAUSE),
        Batch::of(button_edge(false), Duration::ZERO),
    ]
}

pub(crate) fn send(
    kind: SinkKind,
    event: &MouseEvent,
    displays: &[DisplayInfo],
    gate: Gate<'_>,
    deadline: Deadline,
) -> Result<Delivery, AdapterError> {
    let (connector, local) = monitor_under(&event.point, displays).ok_or_else(|| {
        AdapterError::new(
            ErrorCode::ActionFailed,
            "The pointer is outside every readable display",
        )
        .with_disposition(DeliverySemantics::not_delivered())
    })?;
    let sole_output_size = match displays {
        [only] => Some((only.bounds.width as u32, only.bounds.height as u32)),
        _ => None,
    };
    let target = PointerTarget {
        output: connector.clone(),
        sole_output_size,
    };
    send_pointer(
        kind,
        target,
        &click_edges(&connector, &local, &event.button),
        gate,
        deadline,
    )
}

#[cfg(test)]
#[path = "pointer_send_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "pointer_send_peer_tests.rs"]
mod peer_tests;
