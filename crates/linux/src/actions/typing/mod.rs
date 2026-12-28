//! Echo-paced typing on Linux: one transport is opened for the payload, core
//! paces the chunks and reads the field, and its report finishes the action.

use std::sync::Arc;

use agent_desktop_core::typing::{
    self, EchoTransport, FieldObservation, FieldSnapshot, TypingEvidence, TypingReport,
};
use agent_desktop_core::{
    Action, ActionRequest, ActionResult, ActionStep, AdapterError, Deadline, InteractionLease,
    StepMechanism,
};

use crate::actions::call::Target;
use crate::actions::write::text_stream::ChunkWriter;
use crate::actions::write::text_write::{INSERT_LABEL, LiveText};
use crate::actions::write::value_write::{
    ensure_toolkit_applies_writes, ensure_writable, secure_view, text_advertised,
};
use crate::input::deliver::{self, Delivery, ensure_budget, ensure_keyboard_policy};
use crate::input::keyboard::text_plan::plan_stream_keysyms;
use crate::input::keyboard::text_stream_plan::TextStream;
use crate::input::physical::frame_active::ActiveGate;
use crate::input::physical::keyboard_focus;
use crate::input::physical::target_keyboard;
use crate::input::physical::target_world::LiveWorld;
use crate::input::wayland::edge_stream::WaylandStream;
use crate::input::x11::session;
use crate::input::x11::stream::X11Stream;
use crate::system::SharedBus;
use crate::system::display::session_route::{Intent, Route};
use crate::tree::capabilities::echo_read::EchoProbe;
use crate::tree::capabilities::text_selection::utf16_to_code_points;

const BLIND_CHUNK_CHARS: usize = 32;

pub(crate) fn type_text(
    bus: &SharedBus,
    target: &Target<'_>,
    text: &str,
    request: &ActionRequest,
    lease: &InteractionLease,
) -> Result<ActionResult, AdapterError> {
    let secure = target.view().map_or(true, |view| secure_view(&view));
    if request.policy.is_headed() {
        crate::actions::dispatch::physical_first(
            || echo_physical(bus, target, text, request, secure, lease),
            || echo_semantic(bus, target, text, request, secure, lease),
        )
    } else {
        echo_semantic(bus, target, text, request, secure, lease)
    }
}

pub(crate) fn type_physical(
    bus: &SharedBus,
    target: &Target<'_>,
    text: &str,
    request: &ActionRequest,
    lease: &InteractionLease,
) -> Result<ActionResult, AdapterError> {
    let secure = target.view().map_or(true, |view| secure_view(&view));
    echo_physical(bus, target, text, request, secure, lease)
}

fn echo_semantic(
    bus: &SharedBus,
    target: &Target<'_>,
    text: &str,
    request: &ActionRequest,
    secure: bool,
    lease: &InteractionLease,
) -> Result<ActionResult, AdapterError> {
    let deadline = lease.deadline();
    let writer = open_semantic(target, request.policy, secure)?;
    let step = ActionStep::succeeded(INSERT_LABEL)
        .with_mechanism(StepMechanism::SemanticApi)
        .with_verified(false);
    let base = ActionResult::from_execution(&request.action, vec![step]);
    let probe = if secure {
        None
    } else {
        EchoProbe::prepare(bus, target.handle, text.chars().count(), deadline)
            .ok()
            .flatten()
    };
    let mut gate = || Ok(());
    let mut transport = LinuxTransport {
        channel: Channel::Semantic(writer),
        gate: &mut gate,
        probe,
        deadline,
    };
    run(&mut transport, text, base, deadline)
}

fn echo_physical(
    bus: &SharedBus,
    target: &Target<'_>,
    text: &str,
    request: &ActionRequest,
    secure: bool,
    lease: &InteractionLease,
) -> Result<ActionResult, AdapterError> {
    let deadline = lease.deadline();
    ensure_keyboard_policy(request.policy)?;
    ensure_budget(deadline)?;
    let world = LiveWorld::with_caps(bus, lease, Arc::clone(target.caps));
    let route = world.route(Intent::Keyboard, deadline)?;
    world.held_input_recordable(&route)?;
    let active = ActiveGate::new(&world, target.element, &route, deadline);
    let prepared = keyboard_focus::prepare(&world, target.element, request.policy, deadline)?;
    let mut gate = || {
        active.check()?;
        if world.target_focused(target.element, deadline)? {
            world.confirm_keyboard_recipient(deadline)
        } else {
            Err(keyboard_focus::refused())
        }
    };
    let outcome = (|| {
        active.settle()?;
        gate()?;
        let channel = open_physical_channel(&world, target, &route, text, &mut gate, lease)?;
        let step = target_keyboard::physical_step(&route, "type_text");
        let base = ActionResult::from_execution(&request.action, vec![step]);
        let probe = if secure {
            None
        } else {
            EchoProbe::prepare(bus, target.handle, text.chars().count(), deadline)
                .ok()
                .flatten()
        };
        let mut transport = LinuxTransport {
            channel,
            gate: &mut gate,
            probe,
            deadline,
        };
        run(&mut transport, text, base, deadline)
    })()
    .map_err(|error| prepared.account(error))?;
    Ok(crate::input::held_sweep::with_release_details(outcome))
}

fn open_physical_channel<'a>(
    world: &LiveWorld<'_>,
    target: &Target<'_>,
    route: &Route,
    text: &str,
    gate: &mut dyn FnMut() -> Result<(), AdapterError>,
    lease: &InteractionLease,
) -> Result<Channel<'a>, AdapterError> {
    let deadline = lease.deadline();
    match route {
        Route::X11(display) => {
            let map = world.keymap(deadline)?;
            let planner = TextStream::new(map, text)?;
            let stream = session::start_streaming(display, lease)?;
            Ok(Channel::Plans { stream, planner })
        }
        _ => {
            let upfront = plan_stream_keysyms(text);
            let stream = deliver::open_keysym_stream(target.caps, &upfront, gate, deadline)?;
            Ok(Channel::Keysyms(stream))
        }
    }
}

fn open_semantic<'a>(
    target: &'a Target<'a>,
    policy: agent_desktop_core::InteractionPolicy,
    secure: bool,
) -> Result<ChunkWriter<'a>, AdapterError> {
    let view = target.view()?;
    if !text_advertised(view.interfaces()) {
        return Err(crate::actions::click::no_semantic_verb(&Action::TypeText(
            String::new(),
        )));
    }
    ensure_writable(&view)?;
    ensure_toolkit_applies_writes(target, policy, "type")?;
    ChunkWriter::new(LiveText { target }, secure)
}

fn run(
    transport: &mut LinuxTransport<'_>,
    text: &str,
    base: ActionResult,
    deadline: Deadline,
) -> Result<ActionResult, AdapterError> {
    let report = match typing::execute(text, deadline, transport) {
        Ok(report) => report,
        Err(error) => {
            let _ = transport.channel.finish(deadline, false, false);
            return Err(error);
        }
    };
    if report.evidence == TypingEvidence::Unavailable && report.chunks == 0 {
        let sent = match transport.blind_send(text) {
            Ok(sent) => sent,
            Err(error) => {
                let _ = transport.channel.finish(deadline, false, false);
                return Err(error);
            }
        };
        let blind = TypingReport {
            chunks: sent,
            confirmed_units: 0,
            p50_echo_ms: None,
            evidence: TypingEvidence::Unavailable,
        };
        let applied = blind.apply(base);
        return settle(transport, applied, deadline, true);
    }
    let keep = !matches!(report.evidence, TypingEvidence::Dropped { .. });
    let drain = report.evidence != TypingEvidence::Confirmed;
    let applied = report.apply(base);
    if keep {
        settle(transport, applied, deadline, drain)
    } else {
        let _ = transport.channel.finish(deadline, false, false);
        applied
    }
}

fn settle(
    transport: &mut LinuxTransport<'_>,
    applied: Result<ActionResult, AdapterError>,
    deadline: Deadline,
    drain: bool,
) -> Result<ActionResult, AdapterError> {
    match transport.channel.finish(deadline, true, drain) {
        Ok(Some(delivery)) => {
            crate::input::held_sweep::keep_reported(&delivery);
            applied
        }
        Ok(None) => applied,
        Err(error) if applied.is_ok() => Err(error),
        Err(_) => applied,
    }
}

struct LinuxTransport<'a> {
    channel: Channel<'a>,
    gate: &'a mut dyn FnMut() -> Result<(), AdapterError>,
    probe: Option<EchoProbe>,
    deadline: Deadline,
}

impl LinuxTransport<'_> {
    fn blind_send(&mut self, text: &str) -> Result<usize, AdapterError> {
        let chunks = match self.channel {
            Channel::Semantic(_) => vec![text],
            _ => char_chunks(text, BLIND_CHUNK_CHARS),
        };
        for chunk in &chunks {
            self.channel.send(chunk, &mut *self.gate, self.deadline)?;
        }
        Ok(chunks.len())
    }
}

impl EchoTransport for LinuxTransport<'_> {
    fn send(&mut self, text: &str) -> Result<(), AdapterError> {
        self.channel.send(text, &mut *self.gate, self.deadline)
    }

    fn observe(&mut self) -> FieldObservation {
        let Some(probe) = &mut self.probe else {
            return FieldObservation::Unavailable;
        };
        let (value, selection) = match probe.read(self.deadline) {
            Ok(Some(read)) => read,
            Ok(None) => return FieldObservation::Unavailable,
            Err(_) => return FieldObservation::Failed,
        };
        if selection.start == selection.end
            && let Some(caret) = utf16_to_code_points(&value, selection.start)
            && let Channel::Semantic(writer) = &mut self.channel
        {
            writer.observe_caret(caret);
        }
        FieldObservation::Readable(FieldSnapshot {
            value,
            selection: Some(selection),
        })
    }
}

enum Channel<'a> {
    Plans {
        stream: X11Stream,
        planner: TextStream,
    },
    Keysyms(WaylandStream),
    Semantic(ChunkWriter<'a>),
}

impl Channel<'_> {
    fn send(
        &mut self,
        chunk: &str,
        gate: &mut dyn FnMut() -> Result<(), AdapterError>,
        deadline: Deadline,
    ) -> Result<(), AdapterError> {
        match self {
            Self::Plans { stream, planner } => {
                let plan = planner.plan(chunk)?;
                stream.send(plan, &mut *gate)?;
                Ok(())
            }
            Self::Keysyms(stream) => {
                let keys = plan_stream_keysyms(chunk);
                stream.send_chunk(&keys, &mut *gate, deadline)
            }
            Self::Semantic(writer) => writer.send(chunk),
        }
    }

    fn finish(
        &mut self,
        deadline: Deadline,
        keep: bool,
        drain: bool,
    ) -> Result<Option<Delivery>, AdapterError> {
        match self {
            Self::Plans { stream, .. } => stream.finish(drain).map(Some),
            Self::Keysyms(stream) => stream.finish(keep, drain, deadline).map(Some),
            Self::Semantic(_) => Ok(None),
        }
    }
}

/// Splits a blind payload the same way the planner batches keys without
/// splitting a CR LF pair across chunk boundaries.
fn char_chunks(text: &str, size: usize) -> Vec<&str> {
    let mut chunks = Vec::new();
    let mut start = 0;
    let mut count = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((index, character)) = chars.next() {
        let next_is_lf = character == '\r' && chars.peek().is_some_and(|(_, next)| *next == '\n');
        if count == size {
            chunks.push(&text[start..index]);
            start = index;
            count = 0;
        }
        if next_is_lf && count + 1 == size && count > 0 {
            chunks.push(&text[start..index]);
            start = index;
            count = 0;
        }
        if next_is_lf {
            let _ = chars.next();
        }
        count += 1;
    }
    if start < text.len() {
        chunks.push(&text[start..]);
    }
    chunks
}

#[cfg(test)]
#[path = "typing_tests.rs"]
mod tests;
