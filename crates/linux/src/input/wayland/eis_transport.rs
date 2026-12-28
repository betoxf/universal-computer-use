//! The wire that performs the requests of an EIS session: the portal over the
//! session bus and the EIS socket it hands out.

use std::os::fd::OwnedFd;
use std::time::Duration;

use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics};
use serde_json::json;

use super::desktop_error::semantic_action_refusal;
use super::eis_link::{Failure, ReisLink};
use super::eis_session::{EisConnection, Reply, Request};
use super::eis_wire::BusPortal;
use crate::input::held_scope::{HeldScope, unrecorded};
use crate::system::display::endpoint_socket;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::process::process_facts;
use crate::system::process::protected::is_display_owner;

const RESTORE_START_BUDGET: Duration = Duration::from_secs(3);
const POLL_SLICE: Duration = Duration::from_millis(50);
const EIS_SERVICE: &str = "org.freedesktop.portal.RemoteDesktop";

fn not_compositor(owner_pid: Option<u32>) -> AdapterError {
    let mut details = json!({
        "cause": "input_service_not_compositor",
        "backend": EIS_SERVICE,
        "physical_delivery_started": false,
    });
    if let Some(pid) = owner_pid {
        details["owner_pid"] = json!(pid);
    }
    semantic_action_refusal(
        "The EIS socket does not belong to the compositor of this Wayland session, so no input was sent to it",
    )
    .with_details(details)
}

/// Refuses unless the socket's peer owns this session's Wayland display.
pub(super) fn verify_eis_peer(fd: &OwnedFd, deadline: Deadline) -> Result<(), AdapterError> {
    verify_eis_peer_for(fd, &SessionCapabilities::current(), deadline)
}

/// Refuses unless the socket's peer owns the Wayland display of `caps`: a
/// session that is not Wayland has no such peer, and a peer the session cannot
/// prove owns the display is refused too.
pub(super) fn verify_eis_peer_for(
    fd: &OwnedFd,
    caps: &SessionCapabilities,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    if !matches!(caps.desktop(), DesktopTransport::Wayland(_)) {
        return Err(not_compositor(None));
    }
    let Some(pid) = endpoint_socket::attested_pid(fd) else {
        return Err(not_compositor(None));
    };
    if is_display_owner(caps, pid, deadline).unwrap_or(false) {
        return Ok(());
    }
    Err(not_compositor(Some(pid)))
}

pub(crate) struct Budget {
    pub(crate) deadline: Deadline,
    pub(crate) consent: Deadline,
}

/// The one wire that performs requests: the portal over the session bus and
/// the EIS socket it hands out.
pub(crate) struct EisWire {
    portal: BusPortal,
    link: Option<ReisLink>,
}

impl EisWire {
    pub(crate) fn new(portal: BusPortal) -> Self {
        Self { portal, link: None }
    }

    fn connect(&mut self, deadline: Deadline) -> Result<(), AdapterError> {
        let fd: OwnedFd = self.portal.connect_to_eis(deadline)?;
        if let Err(error) = verify_eis_peer(&fd, deadline) {
            let _ = self.portal.close_session();
            return Err(error);
        }
        self.link = Some(ReisLink::connect(fd, deadline)?);
        Ok(())
    }

    fn shut(&mut self) -> Result<(), AdapterError> {
        self.link = None;
        self.portal.close_session()
    }

    fn link(&mut self) -> Result<&mut ReisLink, String> {
        self.link
            .as_mut()
            .ok_or_else(|| "no input connection".to_owned())
    }

    fn perform_request(&mut self, request: &Request, budget: &Budget) -> Reply {
        let deadline = budget.deadline;
        let done = |result: Result<Reply, AdapterError>| result.unwrap_or_else(Reply::Fault);
        match request {
            Request::Lookup(token) => {
                done(self.portal.store_holds(token, deadline).map(Reply::Looked))
            }
            Request::Create => done(
                self.portal
                    .create_session(deadline)
                    .map(|()| Reply::Created),
            ),
            Request::Select(selection) => done(
                self.portal
                    .select_devices(selection, deadline)
                    .map(|()| Reply::Selected),
            ),
            Request::Start { restore } => {
                let wait = if *restore {
                    deadline.capped(RESTORE_START_BUDGET)
                } else {
                    budget.consent
                };
                done(self.portal.start(wait).map(Reply::Started))
            }
            Request::Connect => done(self.connect(deadline).map(|()| Reply::Connected)),
            Request::Close => match self.shut() {
                Ok(()) => Reply::Closed,
                Err(error) => Reply::NotClosed(error),
            },
            Request::Poll { blocking } => {
                let wait = if *blocking {
                    match deadline.remaining_slice(POLL_SLICE) {
                        Ok(wait) => wait,
                        Err(error) => {
                            return Reply::Expired(
                                error.with_disposition(DeliverySemantics::not_delivered()),
                            );
                        }
                    }
                } else {
                    Duration::ZERO
                };
                match self.link().and_then(|link| link.poll(wait)) {
                    Ok(events) => Reply::Events(events),
                    Err(why) => Reply::LinkFault(why),
                }
            }
            Request::Emit(input) => match self.link() {
                Err(why) => Reply::LinkFault(why),
                Ok(link) => match link.emit(input.clone()) {
                    Ok(()) => Reply::Emitted,
                    Err(Failure::Refused(error)) => Reply::Fault(error),
                    Err(Failure::Lost(why)) => Reply::LinkFault(why),
                },
            },
            Request::Finish(_) => Reply::Closed,
        }
    }
}

impl EisConnection for EisWire {
    fn perform(&mut self, request: &Request, budget: &Budget) -> Reply {
        self.perform_request(request, budget)
    }

    fn sync(&mut self, deadline: Deadline) -> Result<Vec<super::eis::LinkEvent>, AdapterError> {
        match self.link.as_mut() {
            Some(link) => link.sync(deadline),
            None => Ok(Vec::new()),
        }
    }

    fn close(&mut self) -> Result<(), AdapterError> {
        self.shut()
    }

    fn keymap(&self) -> Option<String> {
        self.link.as_ref().and_then(ReisLink::keymap)
    }

    fn scope(&self) -> Result<HeldScope, AdapterError> {
        let link = self
            .link
            .as_ref()
            .ok_or_else(|| unrecorded("the input connection is not open"))?;
        let pid = link
            .peer_pid()
            .map_err(|error| unrecorded(&error.to_string()))?;
        let peer = process_facts::peer_instance(pid)
            .ok_or_else(|| unrecorded("the input server cannot be identified"))?;
        Ok(HeldScope {
            transport: "portal-eis".to_owned(),
            endpoint: "org.freedesktop.portal.Desktop".to_owned(),
            peer,
            seat: "eis".to_owned(),
        })
    }
}

#[cfg(test)]
#[path = "eis_transport_tests.rs"]
mod tests;
