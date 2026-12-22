use agent_desktop_core::{AdapterError, DeliverySemantics, ErrorCode};
use serde_json::{Value, json};

pub(crate) const KEYBOARD: u32 = 1;
pub(crate) const POINTER: u32 = 2;
pub(crate) const WANTED: u32 = KEYBOARD | POINTER;

pub(crate) const CAP_KEYBOARD: u32 = 1 << 0;
pub(crate) const CAP_POINTER: u32 = 1 << 1;
pub(crate) const CAP_POINTER_ABSOLUTE: u32 = 1 << 2;
pub(crate) const CAP_BUTTON: u32 = 1 << 3;
pub(crate) const CAP_SCROLL: u32 = 1 << 4;
pub(crate) const CAP_POINTER_ALL: u32 =
    CAP_POINTER | CAP_POINTER_ABSOLUTE | CAP_BUTTON | CAP_SCROLL;
#[cfg(test)]
pub(crate) const CAP_ALL: u32 = CAP_KEYBOARD | CAP_POINTER_ALL;

const TOKEN_LIMIT: usize = 128;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Emit {
    Key {
        code: u32,
        down: bool,
    },
    Button {
        code: u32,
        down: bool,
    },
    Motion {
        dx: f32,
        dy: f32,
    },
    Absolute {
        output: String,
        sole: Option<(u32, u32)>,
        x: f32,
        y: f32,
    },
    Scroll {
        dx: f32,
        dy: f32,
    },
    /// No input: it waits until a device of the class is ready.
    Await {
        class: u32,
    },
}

impl Emit {
    pub(crate) fn class(&self) -> u32 {
        match self {
            Self::Key { .. } => KEYBOARD,
            Self::Await { class } => *class,
            _ => POINTER,
        }
    }

    pub(crate) fn ready_bits(&self) -> u32 {
        match self {
            Self::Key { .. } => CAP_KEYBOARD,
            Self::Button { .. } => CAP_BUTTON,
            Self::Motion { .. } => CAP_POINTER,
            Self::Absolute { .. } => CAP_POINTER_ABSOLUTE,
            Self::Scroll { .. } => CAP_SCROLL,
            Self::Await { class } if *class == KEYBOARD => CAP_KEYBOARD,
            Self::Await { .. } => CAP_POINTER_ALL,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LinkEvent {
    Resumed(u32),
    Paused(u32),
    Removed(u32),
    Disconnected,
}

/// One EIS connection. `poll` waits at most `wait` for server events and
/// reports device readiness and loss; `emit` writes one input and flushes it.

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Selection {
    pub(crate) types: u32,
    pub(crate) restore_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StartAnswer {
    Granted {
        devices: u32,
        restore_token: Option<String>,
    },
    Refused {
        code: u32,
    },
    Unanswered,
}

/// The portal's RemoteDesktop calls for one session, over plain values. It
/// has no Notify call, so no delivery can use the D-Bus input path.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Idle,
    Created,
    Selected,
    Started,
    Connected,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Create,
    Select,
    Start,
    Connect,
    #[cfg_attr(not(test), expect(dead_code))]
    Notify,
    #[cfg_attr(not(test), expect(dead_code))]
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Violation {
    StartWithoutGrant,
    NotifyAfterConnect,
    OutOfOrder,
}

impl Phase {
    pub(crate) fn after(self, step: Step, proven: bool) -> Result<Self, Violation> {
        match (self, step) {
            (_, Step::Close) => Ok(Self::Closed),
            (Self::Idle, Step::Create) => Ok(Self::Created),
            (Self::Created, Step::Select) => Ok(Self::Selected),
            (Self::Selected, Step::Start) if proven => Ok(Self::Started),
            (Self::Selected, Step::Start) => Err(Violation::StartWithoutGrant),
            (Self::Started, Step::Connect) => Ok(Self::Connected),
            (Self::Started, Step::Notify) => Ok(Self::Started),
            (Self::Connected, Step::Notify) => Err(Violation::NotifyAfterConnect),
            _ => Err(Violation::OutOfOrder),
        }
    }
}

/// One region of an input device, in logical pixels, and the output it maps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Area {
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) mapping: Option<String>,
}

/// The position in the space of every region of a point local to `output`.
/// A region names its output in `mapping_id`; a device with one region and no
/// name can only be the one output.
pub(crate) fn locate(
    areas: &[Area],
    output: &str,
    sole: Option<(u32, u32)>,
    x: f32,
    y: f32,
) -> Option<(f32, f32)> {
    let lone_unnamed = match areas {
        [only] if only.mapping.is_none() && sole == Some((only.width, only.height)) => Some(only),
        _ => None,
    };
    areas
        .iter()
        .find(|area| area.mapping.as_deref() == Some(output))
        .or(lone_unnamed)
        .filter(|area| x >= 0.0 && y >= 0.0 && x < area.width as f32 && y < area.height as f32)
        .map(|area| (area.x as f32 + x, area.y as f32 + y))
}

/// The position of a point local to `output` in the space of the regions, or
/// the refusal that nothing was sent for it.
pub(crate) fn resolve(
    areas: &[Area],
    output: &str,
    sole: Option<(u32, u32)>,
    x: f32,
    y: f32,
) -> Result<(f32, f32), AdapterError> {
    locate(areas, output, sole, x, y).ok_or_else(|| {
        AdapterError::new(
            ErrorCode::ActionNotSupported,
            "A position on an output cannot be sent through the portal input connection",
        )
        .with_details(json!({
            "physical_delivery_started": false,
            "cause": "display_mapping",
            "reason": format!("no input region maps output {output} at {x},{y}"),
        }))
        .with_disposition(DeliverySemantics::not_delivered())
    })
}

pub(crate) fn valid_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= TOKEN_LIMIT
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub(crate) fn no_grant(reason: &'static str) -> AdapterError {
    AdapterError::new(
        ErrorCode::PermDenied,
        "No desktop portal RemoteDesktop grant exists for this session",
    )
    .with_suggestion(
        "Run 'agent-desktop permissions --request' and let a person answer the desktop's consent dialog, then retry",
    )
    .with_details(json!({
        "kind": "remote_desktop_grant_missing",
        "reason": reason,
        "portal_started": false,
    }))
    .with_disposition(DeliverySemantics::not_delivered())
}

pub(crate) fn refused(code: u32) -> AdapterError {
    let message = if code == 1 {
        "A person denied the desktop portal's RemoteDesktop request"
    } else {
        "The desktop portal ended the RemoteDesktop request without a grant"
    };
    AdapterError::new(ErrorCode::PermDenied, message)
        .with_suggestion("Run 'agent-desktop permissions --request' again and choose Allow")
        .with_details(json!({ "kind": "remote_desktop_refused", "response": code }))
        .with_disposition(DeliverySemantics::not_delivered())
}

pub(crate) fn unanswered(restore: bool) -> AdapterError {
    AdapterError::new(
        ErrorCode::Timeout,
        "The RemoteDesktop consent was closed without an answer",
    )
    .with_suggestion(
        "Cancellation is unconfirmed: check that no consent dialog stays open, then run 'agent-desktop permissions --request' and answer it",
    )
    .with_details(json!({
        "kind": "portal_consent_unanswered",
        "cancellation": "unconfirmed",
        "restore": restore,
        "retryable": false,
    }))
    .with_disposition(DeliverySemantics::not_delivered())
}

pub(crate) fn omitted(class: u32) -> AdapterError {
    let device = if class == KEYBOARD {
        "keyboard"
    } else {
        "pointer"
    };
    AdapterError::new(
        ErrorCode::PermDenied,
        format!("The RemoteDesktop grant does not include the {device}"),
    )
    .with_suggestion("Run 'agent-desktop permissions --request' and allow keyboard and pointer")
    .with_details(json!({ "kind": "remote_desktop_device_omitted", "device": device }))
    .with_disposition(DeliverySemantics::not_delivered())
}

pub(crate) fn out_of_order(violation: Violation) -> AdapterError {
    AdapterError::internal(format!(
        "The RemoteDesktop session left its order: {violation:?}"
    ))
}

pub(crate) fn session_closed_error() -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        "The RemoteDesktop session is closed",
    )
    .with_disposition(DeliverySemantics::not_delivered())
}

pub(crate) fn lost_error(why: &str, held: &Held) -> AdapterError {
    let error = AdapterError::new(
        ErrorCode::ActionFailed,
        format!("The input connection to the desktop ended: {why}"),
    )
    .with_details(json!({
        "kind": "eis_connection_lost",
        "held": held.snapshot(),
        "session_closed": true,
    }));
    if !held.is_empty() {
        error
            .with_suggestion("Some keys or buttons were pressed and not confirmed released; the session was asked to close to release them. Check the application state before retrying")
            .with_disposition(DeliverySemantics::uncertain())
    } else {
        error.with_disposition(DeliverySemantics::not_delivered())
    }
}

/// The keys and buttons pressed and not yet confirmed released.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Held {
    keys: Vec<u32>,
    buttons: Vec<u32>,
}

impl Held {
    pub(crate) fn arm(&mut self, input: &Emit) {
        match input {
            Emit::Key { code, down: true } if !self.keys.contains(code) => self.keys.push(*code),
            Emit::Button { code, down: true } if !self.buttons.contains(code) => {
                self.buttons.push(*code);
            }
            _ => {}
        }
    }

    pub(crate) fn disarm(&mut self, input: &Emit) {
        match input {
            Emit::Key { code, down: false } => self.keys.retain(|held| held != code),
            Emit::Button { code, down: false } => self.buttons.retain(|held| held != code),
            _ => {}
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.keys.is_empty() && self.buttons.is_empty()
    }

    pub(crate) fn holds(&self, bits: u32) -> bool {
        (bits & CAP_KEYBOARD != 0 && !self.keys.is_empty())
            || (bits & CAP_BUTTON != 0 && !self.buttons.is_empty())
    }

    pub(crate) fn snapshot(&self) -> Value {
        json!({ "keys": self.keys, "buttons": self.buttons })
    }
}

/// Applies link events to the ready bits and names a loss: a disconnect, or a
/// device that paused or went away while input of its kind was held.
pub(crate) fn absorb(events: &[LinkEvent], ready: &mut u32, held: &Held) -> Option<&'static str> {
    for event in events {
        match *event {
            LinkEvent::Resumed(bits) => *ready |= bits,
            LinkEvent::Paused(bits) | LinkEvent::Removed(bits) => {
                *ready &= !bits;
                if held.holds(bits) {
                    return Some("a device stopped while input was held");
                }
            }
            LinkEvent::Disconnected => return Some("the connection was closed"),
        }
    }
    None
}
