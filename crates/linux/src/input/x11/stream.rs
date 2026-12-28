//! The caller's handle on one persistent X11 typing worker: each chunk is a
//! pre-planned `Plan` handed to the worker, and the focus gate is answered
//! here between chunks.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};

use agent_desktop_core::{AdapterError, Deadline};

use super::progress::Progress;
use super::session::WORKER_GRACE;
use super::signal_release::Armed;
use super::worker::{ABORT_SUGGESTION, StreamReply, StreamRequest, mark_started};
use crate::input::deliver::{Delivery, Gate};
use crate::input::plan::Plan;
use crate::input::release_state::ReleaseState;

pub(crate) struct X11Stream {
    requests: Sender<StreamRequest>,
    replies: Receiver<StreamReply>,
    proceed: Sender<bool>,
    progress: Arc<Progress>,
    _armed: Option<Armed>,
    deadline: Deadline,
    delivered: u32,
    finished: bool,
}

impl X11Stream {
    pub(crate) fn new(
        requests: Sender<StreamRequest>,
        replies: Receiver<StreamReply>,
        proceed: Sender<bool>,
        progress: Arc<Progress>,
        armed: Option<Armed>,
        deadline: Deadline,
    ) -> Self {
        Self {
            requests,
            replies,
            proceed,
            progress,
            _armed: armed,
            deadline,
            delivered: 0,
            finished: false,
        }
    }

    fn stopped(&self) -> AdapterError {
        self.failed(AdapterError::internal(
            "The input worker ended without an answer",
        ))
    }

    fn failed(&self, error: AdapterError) -> AdapterError {
        let started = self.progress.has_started() || self.delivered > 0;
        let error = mark_started(error, started);
        ReleaseState::resumed(self.progress.delivered(), self._armed.is_some() && started)
            .enrich_error(error, ABORT_SUGGESTION)
    }

    fn next(&mut self) -> Result<StreamReply, AdapterError> {
        match self
            .replies
            .recv_timeout(self.deadline.remaining() + WORKER_GRACE)
        {
            Ok(reply) => Ok(reply),
            Err(RecvTimeoutError::Timeout) => {
                self.finished = true;
                self.progress.cancel();
                Err(self.failed(self.deadline.timeout_error()))
            }
            Err(RecvTimeoutError::Disconnected) => {
                self.finished = true;
                self.progress.cancel();
                Err(self.stopped())
            }
        }
    }

    fn request(&mut self, request: StreamRequest) -> Result<(), AdapterError> {
        self.requests.send(request).map_err(|_| {
            self.finished = true;
            self.stopped()
        })
    }

    /// Waits until the worker is connected and has released stale input, so a
    /// stream that cannot start reports its own error before any key is sent.
    pub(crate) fn open(&mut self) -> Result<(), AdapterError> {
        self.request(StreamRequest::Open)?;
        match self.next()? {
            StreamReply::Sent(result) => result.map(|_| ()),
            StreamReply::Done(outcome) => {
                self.finished = true;
                outcome.map(|_| ())
            }
            StreamReply::Gate => Ok(()),
        }
    }

    pub(crate) fn send(&mut self, plan: Plan, gate: Gate<'_>) -> Result<u32, AdapterError> {
        self.request(StreamRequest::Plan(plan))?;
        loop {
            match self.next()? {
                StreamReply::Gate => {
                    let answer = gate();
                    let _ = self.proceed.send(answer.is_ok());
                    if let Err(error) = answer {
                        self.finished = true;
                        self.progress.cancel();
                        return Err(self.failed(error));
                    }
                }
                StreamReply::Sent(result) => {
                    if let Ok(events) = &result {
                        self.delivered = *events;
                    }
                    return result;
                }
                StreamReply::Done(outcome) => {
                    self.finished = true;
                    return outcome.map(|delivery| delivery.delivered_events);
                }
            }
        }
    }

    pub(crate) fn finish(&mut self, drain: bool) -> Result<Delivery, AdapterError> {
        if self.finished {
            return Ok(Delivery {
                delivered_events: self.delivered,
                emergency_release_posted: false,
            });
        }
        self.finished = true;
        self.request(StreamRequest::Finish { drain })?;
        loop {
            match self.next()? {
                StreamReply::Gate => {
                    let _ = self.proceed.send(true);
                }
                StreamReply::Sent(_) => {}
                StreamReply::Done(outcome) => return outcome,
            }
        }
    }
}

impl Drop for X11Stream {
    fn drop(&mut self) {
        if !self.finished {
            self.progress.cancel();
            let _ = self.proceed.send(false);
        }
    }
}
