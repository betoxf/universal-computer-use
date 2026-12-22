use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, ErrorCode};
use serde_json::json;

use super::eis::*;
use super::eis_transport::{Budget, EisWire};
use crate::input::held_scope::HeldScope;

/// What the machines ask the wire to do. Each request has one reply.
#[derive(Debug)]
pub(crate) enum Request {
    Lookup(String),
    Create,
    Select(Selection),
    Start { restore: bool },
    Connect,
    Close,
    Poll { blocking: bool },
    Emit(Emit),
    Finish(Result<Done, AdapterError>),
}

#[derive(Debug)]
pub(crate) enum Reply {
    Looked(bool),
    Created,
    Selected,
    Started(StartAnswer),
    Connected,
    Closed,
    NotClosed(AdapterError),
    Events(Vec<LinkEvent>),
    Emitted,
    Fault(AdapterError),
    LinkFault(String),
    Expired(AdapterError),
}

#[derive(Debug, PartialEq)]
pub(crate) enum Done {
    Opened { granted: u32, token: Option<String> },
    Sent,
}

/// Portal opening sequence: requires proven grant before Start and closes on failure.
pub(crate) struct Opening {
    phase: Phase,
    proven: bool,
    restore: bool,
    selection: Selection,
    lookup: Option<String>,
    failing: Option<AdapterError>,
    granted: u32,
    token: Option<String>,
}

impl Opening {
    fn blank(restore: bool, restore_token: Option<String>) -> Self {
        Self {
            phase: Phase::Idle,
            proven: false,
            restore,
            selection: Selection {
                types: WANTED,
                restore_token,
            },
            lookup: None,
            failing: None,
            granted: 0,
            token: None,
        }
    }

    /// Restores from a stored token after permission-store proof.
    pub(crate) fn restoring(stored: Option<&str>) -> (Self, Request) {
        let mut opening = Self::blank(true, None);
        let Some(token) = stored.filter(|token| valid_token(token)) else {
            return (
                opening,
                Request::Finish(Err(no_grant("no stored restore token"))),
            );
        };
        opening.selection.restore_token = Some(token.to_owned());
        opening.lookup = Some(token.to_owned());
        (opening, Request::Lookup(token.to_owned()))
    }

    /// The consent flow, which only `permissions --request` starts.
    pub(crate) fn consenting() -> (Self, Request) {
        let mut opening = Self::blank(false, None);
        opening.proven = true;
        let request = opening.advance(Step::Create, Request::Create);
        (opening, request)
    }

    fn advance(&mut self, step: Step, request: Request) -> Request {
        match self.phase.after(step, self.proven) {
            Ok(phase) => {
                self.phase = phase;
                request
            }
            Err(violation) => self.fail(out_of_order(violation)),
        }
    }

    fn fail(&mut self, error: AdapterError) -> Request {
        if self.phase == Phase::Idle {
            return Request::Finish(Err(error));
        }
        self.phase = Phase::Closed;
        self.failing = Some(error);
        Request::Close
    }

    pub(crate) fn step(&mut self, reply: Reply) -> Request {
        if let Some(error) = self.failing.take() {
            return Request::Finish(Err(error));
        }
        match reply {
            Reply::Looked(true) if self.lookup.take().is_some() => {
                self.proven = true;
                self.advance(Step::Create, Request::Create)
            }
            Reply::Looked(_) => {
                let why = "the portal permission store has no such grant";
                Request::Finish(Err(no_grant(why)))
            }
            Reply::Created => {
                let select = Request::Select(self.selection.clone());
                self.advance(Step::Select, select)
            }
            Reply::Selected => {
                let start = Request::Start {
                    restore: self.restore,
                };
                self.advance(Step::Start, start)
            }
            Reply::Started(StartAnswer::Granted {
                devices,
                restore_token,
            }) if devices & WANTED == WANTED => {
                self.granted = devices;
                self.token = restore_token;
                self.advance(Step::Connect, Request::Connect)
            }
            Reply::Started(StartAnswer::Granted { devices, .. }) if devices & WANTED != 0 => {
                self.fail(omitted(WANTED & !devices))
            }
            Reply::Started(StartAnswer::Granted { .. }) => self.fail(refused(0)),
            Reply::Started(StartAnswer::Refused { code }) => self.fail(refused(code)),
            Reply::Started(StartAnswer::Unanswered) => self.fail(unanswered(self.restore)),
            Reply::Connected => Request::Finish(Ok(Done::Opened {
                granted: self.granted,
                token: self.token.take(),
            })),
            Reply::Fault(error) | Reply::Expired(error) => self.fail(error),
            Reply::LinkFault(why) => self.fail(AdapterError::internal(why)),
            _ => self.fail(out_of_order(Violation::OutOfOrder)),
        }
    }
}

/// One input delivery over a connected EIS session.
pub(crate) struct Delivery {
    granted: u32,
    ready: u32,
    held: Held,
    closed: bool,
    close_error: Option<AdapterError>,
    input: Option<Emit>,
    failing: Option<AdapterError>,
}

impl Delivery {
    pub(crate) fn new(granted: u32) -> Self {
        Self {
            granted,
            ready: 0,
            held: Held::default(),
            closed: false,
            close_error: None,
            input: None,
            failing: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn held(&self) -> &Held {
        &self.held
    }

    pub(crate) fn closed(&self) -> bool {
        self.closed
    }

    pub(crate) fn close(&mut self) -> Request {
        self.closed = true;
        Request::Close
    }

    pub(crate) fn send(&mut self, input: Emit) -> Request {
        if self.closed {
            return Request::Finish(Err(session_closed_error()));
        }
        let class = input.class();
        if self.granted & class == 0 {
            return Request::Finish(Err(omitted(class)));
        }
        let need = input.ready_bits();
        self.input = Some(input);
        Request::Poll {
            blocking: self.ready & need != need,
        }
    }

    fn not_closed(&mut self, error: AdapterError, cause: AdapterError) -> AdapterError {
        self.close_error = Some(cause.clone());
        let mut details = error.details.clone().unwrap_or_else(|| json!({}));
        details["session_closed"] = json!(false);
        details["close_failed"] = json!(cause.message);
        let error = error.with_details(details);
        if self.held.is_empty() {
            return error;
        }
        error
            .with_suggestion("Some keys or buttons were pressed and the session could not be closed, so they may stay held. Release them by hand and check the application state before retrying")
            .with_disposition(DeliverySemantics::uncertain())
    }

    pub(crate) fn take_close_error(&mut self) -> Option<AdapterError> {
        self.close_error.take()
    }

    fn lose(&mut self, why: &str) -> Request {
        self.failing = Some(lost_error(why, &self.held));
        self.close()
    }

    pub(crate) fn step(&mut self, reply: Reply) -> Request {
        if let Some(error) = self.failing.take() {
            return Request::Finish(Err(match reply {
                Reply::NotClosed(cause) => self.not_closed(error, cause),
                _ => error,
            }));
        }
        let Some(input) = self.input.clone() else {
            return Request::Finish(Err(AdapterError::internal("No input is being delivered")));
        };
        let need = input.ready_bits();
        match reply {
            Reply::Events(events) => {
                if let Some(why) = absorb(&events, &mut self.ready, &self.held) {
                    return self.lose(why);
                }
                if self.ready & need != need {
                    return Request::Poll { blocking: true };
                }
                self.held.arm(&input);
                Request::Emit(input)
            }
            Reply::Emitted => {
                self.held.disarm(&input);
                Request::Finish(Ok(Done::Sent))
            }
            Reply::LinkFault(why) => self.lose(&why),
            Reply::Expired(error) | Reply::Fault(error) => Request::Finish(Err(error)),
            _ => self.lose("the connection gave an unexpected reply"),
        }
    }
}

/// Connection seam driven by `EisSession`.
pub(crate) trait EisConnection {
    fn perform(&mut self, request: &Request, budget: &Budget) -> Reply;
    fn sync(&mut self, deadline: Deadline) -> Result<Vec<LinkEvent>, AdapterError>;
    fn close(&mut self) -> Result<(), AdapterError>;
    fn scope(&self) -> Result<HeldScope, AdapterError>;
    fn keymap(&self) -> Option<String>;
}

pub(crate) struct EisSession<W: EisConnection = EisWire> {
    wire: W,
    delivery: Delivery,
}

fn drive(
    wire: &mut impl EisConnection,
    mut request: Request,
    budget: &Budget,
    mut step: impl FnMut(Reply) -> Request,
) -> Result<Done, AdapterError> {
    loop {
        if let Request::Finish(done) = request {
            return done;
        }
        let reply = wire.perform(&request, budget);
        request = step(reply);
    }
}

impl<W: EisConnection> EisSession<W> {
    pub(crate) fn open(
        mut wire: W,
        (mut opening, first): (Opening, Request),
        budget: &Budget,
    ) -> Result<(Self, Option<String>), AdapterError> {
        match drive(&mut wire, first, budget, |reply| opening.step(reply))? {
            Done::Opened { granted, token } => Ok((
                Self {
                    wire,
                    delivery: Delivery::new(granted),
                },
                token,
            )),
            Done::Sent => Err(AdapterError::internal("The session opened without a grant")),
        }
    }

    pub(crate) fn restore(
        wire: W,
        stored: Option<&str>,
        deadline: Deadline,
    ) -> Result<(Self, Option<String>), AdapterError> {
        let budget = Budget {
            deadline,
            consent: deadline,
        };
        Self::open(wire, Opening::restoring(stored), &budget)
    }

    pub(crate) fn request(
        wire: W,
        consent: Deadline,
        deadline: Deadline,
    ) -> Result<(Self, Option<String>), AdapterError> {
        Self::open(wire, Opening::consenting(), &Budget { deadline, consent })
    }

    pub(crate) fn send(&mut self, input: Emit, deadline: Deadline) -> Result<(), AdapterError> {
        let budget = Budget {
            deadline,
            consent: deadline,
        };
        let first = self.delivery.send(input);
        let delivery = &mut self.delivery;
        drive(&mut self.wire, first, &budget, |reply| delivery.step(reply)).map(|_| ())
    }

    pub(crate) fn keymap(&self) -> Option<String> {
        self.wire.keymap()
    }

    pub(crate) fn scope(&self) -> Result<HeldScope, AdapterError> {
        self.wire.scope()
    }

    pub(crate) fn sync(&mut self, deadline: Deadline) -> Result<(), AdapterError> {
        if self.delivery.closed() {
            return Ok(());
        }
        let events = self.wire.sync(deadline)?;
        if let Some(why) = absorb(&events, &mut self.delivery.ready, &self.delivery.held) {
            return Err(AdapterError::new(
                ErrorCode::ActionFailed,
                format!("The input connection to the desktop ended: {why}"),
            ));
        }
        Ok(())
    }

    pub(crate) fn close(&mut self) -> Result<(), AdapterError> {
        if self.delivery.closed() {
            return self.delivery.take_close_error().map_or(Ok(()), Err);
        }
        self.delivery.close();
        self.wire.close()
    }
}

impl<W: EisConnection> Drop for EisSession<W> {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

#[cfg(test)]
#[path = "eis_session_tests.rs"]
mod tests;
