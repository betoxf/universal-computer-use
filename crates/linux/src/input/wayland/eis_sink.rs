//! The portal EIS session as a `WaylandSink`. It maps each keysym edge to the
//! evdev codes of the keymap the device offers, sends them one by one through `EisSession`, and
//! never journals, gates or sleeps: `edge_send::drive` does.

use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, ErrorCode};
use serde_json::json;

use super::eis::{Emit, KEYBOARD};
use super::eis_keymap::{altgr_code, is_altgr_level, is_shift_level, shift_code, stroke_of};
use super::eis_session::{EisConnection, EisSession};
use super::eis_transport::EisWire;
use super::eis_wire::restore_stored;
use super::layout::outside_layout_error;
use super::sink::{Edge, Emitted, SinkNeed, WaylandSink};
use super::virtual_keymap::KeyTable;
use crate::input::held_scope::HeldScope;
use crate::input::keyboard::key_names::{KEYSYM_SHIFT_L, KEYSYM_SHIFT_R};

pub(crate) struct EisSink<W: EisConnection = EisWire> {
    session: EisSession<W>,
    shift_held: bool,
    altgr_held: bool,
    table: Option<KeyTable>,
    sole_output_size: Option<(u32, u32)>,
}

pub(crate) fn unsupported(what: &str, detail: String) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionNotSupported,
        format!("{what} cannot be sent through the portal input connection"),
    )
    .with_details(json!({ "physical_delivery_started": false, "cause": detail }))
    .with_disposition(DeliverySemantics::not_delivered())
}

impl EisSink {
    pub(crate) fn connect(deadline: Deadline) -> Result<Self, AdapterError> {
        restore_stored(deadline).map(Self::over)
    }
}

impl<W: EisConnection> EisSink<W> {
    pub(crate) fn over(session: EisSession<W>) -> Self {
        Self {
            session,
            shift_held: false,
            altgr_held: false,
            table: None,
            sole_output_size: None,
        }
    }

    fn table(&mut self, deadline: Deadline) -> Result<&KeyTable, AdapterError> {
        if self.table.is_none() {
            self.session
                .send(Emit::Await { class: KEYBOARD }, deadline)?;
            let text = self
                .session
                .keymap()
                .ok_or_else(|| layout_unproven("the keyboard device offers no keymap"))?;
            let table = KeyTable::parse(&text);
            if !table.single_group() {
                return Err(layout_unproven("the keymap has more than one group"));
            }
            self.table = Some(table);
        }
        self.table
            .as_ref()
            .ok_or_else(|| layout_unproven("the keymap was not read"))
    }

    fn key_emits(&mut self, keysym: u32, down: bool) -> Result<Vec<Emit>, AdapterError> {
        let table = self
            .table
            .as_ref()
            .ok_or_else(|| layout_unproven("the keymap was not read"))?;
        let stroke = stroke_of(table, keysym).ok_or_else(outside_layout_error)?;
        if keysym == KEYSYM_SHIFT_L || keysym == KEYSYM_SHIFT_R {
            self.shift_held = down;
        } else if keysym == 0xfe03 {
            self.altgr_held = down;
        }
        let mut mods = Vec::new();
        if is_shift_level(&stroke) && !self.shift_held {
            mods.push(
                shift_code(table).ok_or_else(|| layout_unproven("the keymap has no Shift key"))?,
            );
        }
        if is_altgr_level(&stroke) && !self.altgr_held {
            mods.push(
                altgr_code(table).ok_or_else(|| layout_unproven("the keymap has no AltGr key"))?,
            );
        }
        let key = Emit::Key {
            code: stroke.code,
            down,
        };
        let mut emits = Vec::with_capacity(mods.len() + 1);
        if down {
            for code in mods {
                emits.push(Emit::Key { code, down: true });
            }
            emits.push(key);
        } else {
            emits.push(key);
            for code in mods.into_iter().rev() {
                emits.push(Emit::Key { code, down: false });
            }
        }
        Ok(emits)
    }

    fn edge_emits(&mut self, edge: &Edge) -> Result<Vec<Emit>, AdapterError> {
        match edge {
            Edge::Key { keysym, down } => self.key_emits(*keysym, *down),
            Edge::Button { code, down } => Ok(vec![Emit::Button {
                code: *code,
                down: *down,
            }]),
            Edge::MotionRelative { dx, dy } => Ok(vec![Emit::Motion {
                dx: *dx as f32,
                dy: *dy as f32,
            }]),
            Edge::MotionAbsolute { output, x, y } => Ok(vec![Emit::Absolute {
                output: output.clone(),
                sole: self.sole_output_size,
                x: *x as f32,
                y: *y as f32,
            }]),
            Edge::Axis { dx, dy } => Ok(vec![Emit::Scroll {
                dx: (*dx as f32) * 15.0,
                dy: (*dy as f32) * 15.0,
            }]),
            Edge::Frame | Edge::Sync => Ok(Vec::new()),
        }
    }
}

impl<W: EisConnection> WaylandSink for EisSink<W> {
    fn open(&mut self, need: &SinkNeed, deadline: Deadline) -> Result<HeldScope, AdapterError> {
        self.sole_output_size = need.sole_output_size;
        if !need.keysyms.is_empty() {
            let table = self.table(deadline)?;
            if need
                .keysyms
                .iter()
                .any(|keysym| stroke_of(table, *keysym).is_none())
            {
                return Err(outside_layout_error());
            }
        }
        self.session.scope()
    }

    fn emit(&mut self, batch: &[Edge], deadline: Deadline) -> Result<Emitted, AdapterError> {
        if batch.iter().any(|edge| matches!(edge, Edge::Key { .. })) {
            self.table(deadline)?;
        }
        for edge in batch {
            if matches!(edge, Edge::Sync) {
                self.session.sync(deadline)?;
                continue;
            }
            for input in self.edge_emits(edge)? {
                self.session.send(input, deadline)?;
            }
        }
        Ok(Emitted::Sent)
    }

    fn finish(&mut self, keep: bool, deadline: Deadline) -> Result<(), AdapterError> {
        if keep {
            return Ok(());
        }
        let synced = self.session.sync(deadline);
        let closed = self.session.close();
        synced.and(closed)
    }
}

fn layout_unproven(why: &str) -> AdapterError {
    unsupported("A key", format!("keyboard_layout_unproven: {why}"))
}

#[cfg(test)]
#[path = "eis_sink_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "eis_pointer_tests.rs"]
mod pointer_tests;
