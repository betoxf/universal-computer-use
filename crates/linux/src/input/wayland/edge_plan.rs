//! The batches of a keyboard call: the bootstrap Shift tap and one batch per
//! keysym edge, the last one followed by a drain pause.

use std::time::Duration;

use super::edge_send::Batch;
use super::sink::Edge;
use crate::input::keyboard::key_names::KEYSYM_SHIFT_L;
use crate::input::keyboard::keysym_step::KeysymStep;

pub(super) const DRAIN: Duration = Duration::from_millis(150);
const SHIFT_SETTLE: Duration = Duration::from_millis(100);

pub(crate) fn lead_batches() -> Vec<Batch> {
    let shift = |down| {
        vec![Edge::Key {
            keysym: KEYSYM_SHIFT_L,
            down,
        }]
    };
    vec![
        Batch::of(shift(true), Duration::ZERO),
        Batch::of(shift(false), SHIFT_SETTLE),
    ]
}

pub(crate) fn keysym_batches(chunks: &[Vec<KeysymStep>]) -> Vec<Batch> {
    let mut batches: Vec<Batch> = chunks
        .iter()
        .flatten()
        .map(|step| {
            Batch::of(
                vec![Edge::Key {
                    keysym: step.keysym,
                    down: step.down,
                }],
                Duration::ZERO,
            )
        })
        .collect();
    if let Some(last) = batches.last_mut() {
        last.settle = DRAIN;
    }
    batches
}

/// Converts one echo-streamed chunk of keysym steps into edge batches without
/// a trailing fixed drain sleep.
pub(crate) fn keysym_stream_batches(keys: &[KeysymStep]) -> Vec<Batch> {
    keys.iter()
        .map(|step| {
            Batch::of(
                vec![Edge::Key {
                    keysym: step.keysym,
                    down: step.down,
                }],
                Duration::ZERO,
            )
        })
        .collect()
}
