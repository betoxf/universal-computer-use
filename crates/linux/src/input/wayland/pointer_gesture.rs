//! A pointer plan as Wayland edge batches. A move becomes an absolute motion
//! on the output under it, the first one followed by a round trip so the
//! target sees the pointer enter before a press. A wheel button pair becomes
//! one axis step. A pause becomes the settle of the batch before it.

use std::time::Duration;

use agent_desktop_core::{AdapterError, Modifier, Point};

use super::edge_send::Batch;
use super::pointer_map::{aim_at, spans_outputs};
use super::sink::Edge;
use crate::input::keyboard::key_names::modifier_keysym;
use crate::input::plan::Plan;
use crate::input::step::Step;
use crate::system::display::wayland_outputs::OutputLayout;

const ENTER_SETTLE: Duration = Duration::from_millis(150);
const BTN_LEFT: u32 = 272;
const BTN_RIGHT: u32 = 273;
const BTN_MIDDLE: u32 = 274;

fn evdev_button(code: u8) -> Option<u32> {
    match code {
        1 => Some(BTN_LEFT),
        2 => Some(BTN_MIDDLE),
        3 => Some(BTN_RIGHT),
        _ => None,
    }
}

fn wheel_step(code: u8) -> Option<(f64, f64)> {
    match code {
        4 => Some((0.0, -1.0)),
        5 => Some((0.0, 1.0)),
        6 => Some((-1.0, 0.0)),
        7 => Some((1.0, 0.0)),
        _ => None,
    }
}

fn unplannable() -> AdapterError {
    AdapterError::internal("A pointer plan holds a step the virtual pointer cannot send")
}

pub(crate) fn batches_of(
    layout: &OutputLayout,
    plans: &[Plan],
    modifiers: &[Modifier],
) -> Result<(String, Vec<Batch>), AdapterError> {
    let mut output: Option<String> = None;
    let mut batches: Vec<Batch> = Vec::new();
    let held = |down: bool| -> Vec<Batch> {
        modifiers
            .iter()
            .map(|modifier| {
                let keysym = modifier_keysym(modifier);
                Batch::of(vec![Edge::Key { keysym, down }], Duration::ZERO)
            })
            .collect()
    };
    batches.extend(held(true));
    for step in plans.iter().flat_map(|plan| &plan.steps) {
        match step {
            Step::MoveTo { x, y } => {
                let aim = aim_at(
                    layout,
                    &Point {
                        x: f64::from(*x),
                        y: f64::from(*y),
                    },
                )?;
                let first = output.is_none();
                if output.get_or_insert_with(|| aim.output.clone()) != &aim.output {
                    return Err(spans_outputs());
                }
                let motion = Edge::MotionAbsolute {
                    output: aim.output,
                    x: aim.local.x,
                    y: aim.local.y,
                };
                batches.push(if first {
                    Batch::of(vec![motion, Edge::Sync], ENTER_SETTLE)
                } else {
                    Batch::of(vec![motion], Duration::ZERO)
                });
            }
            Step::Button { code, down } => {
                if let Some(code) = evdev_button(*code) {
                    batches.push(Batch::of(
                        vec![Edge::Button { code, down: *down }],
                        Duration::ZERO,
                    ));
                } else if let Some((dx, dy)) = wheel_step(*code) {
                    if *down {
                        batches.push(Batch::of(vec![Edge::Axis { dx, dy }], Duration::ZERO));
                    }
                } else {
                    return Err(unplannable());
                }
            }
            Step::Pause(duration) => {
                if let Some(last) = batches.last_mut() {
                    last.settle += *duration;
                }
            }
            Step::CheckTextState | Step::Key { .. } | Step::Keymap(_) => {
                return Err(unplannable());
            }
        }
    }
    batches.extend(held(false).into_iter().rev());
    let output = output.ok_or_else(unplannable)?;
    Ok((output, batches))
}

#[cfg(test)]
#[path = "pointer_gesture_tests.rs"]
mod tests;
