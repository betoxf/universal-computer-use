//! The scroll-into-view decision as a pure state machine. `Scroller::step`
//! takes the last reply and the time since the call began, and answers the
//! next request. `scroll_ref.rs` performs the requests on the bus.

use std::time::Duration;

use agent_desktop_core::{AdapterError, DeliverySemantics, ErrorCode};
use serde_json::json;

use super::scroll_plan::{
    Axis, BarRange, MAX_WRITES, OBSERVE_WINDOW, POLL_INTERVAL, Rung, Step, aim_for, axis_of,
    next_value, rungs_for,
};
use super::scroll_ref::{BarFound, Geometry, View};
use crate::system::focus::focus_cause::{Cause as FocusCause, refusal};
use crate::tree::Extents;
use crate::tree::placement::offscreen::usable;
use crate::tree::properties::toolkit_id::ToolkitId;

#[derive(Debug)]
pub(crate) enum Request {
    View,
    Toolkit,
    Geometry,
    Observe,
    ScrollTo,
    FindBar(Axis),
    Range,
    Write(f64),
    Pause(Duration),
    Done(Result<bool, AdapterError>),
}

#[derive(Debug)]
pub(crate) enum Reply {
    Start,
    View(View),
    Toolkit(ToolkitId),
    Geometry(Geometry),
    Observed(Option<bool>),
    Scrolled(bool),
    Bar(BarFound),
    Range(Option<BarRange>),
    Written,
    Paused,
    Failed(AdapterError),
}

/// Why a scroll ended without the target on screen, weakest cause first: a
/// later cause is more specific than an earlier one and replaces it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Cause {
    NoRoute,
    NoContainer,
    NoBar,
    CannotAim,
    AtLimit,
    NotRealised,
    TargetHidden,
    BoundsNotProvable,
    VisibilityUnknown,
}

impl Cause {
    fn name(self) -> &'static str {
        match self {
            Self::NoRoute => "no_scroll_route",
            Self::NoContainer => "no_scroll_container",
            Self::NoBar => "no_scroll_bar",
            Self::CannotAim => "target_position_unknown",
            Self::AtLimit => "scroll_bar_at_limit",
            Self::NotRealised => "target_not_realised",
            Self::TargetHidden => "target_hidden",
            Self::BoundsNotProvable => "bounds_not_provable",
            Self::VisibilityUnknown => "target_visibility_unknown",
        }
    }

    fn message(self) -> &'static str {
        match self {
            Self::NoRoute => "No way of scrolling this element into view is known",
            Self::NoContainer => "The element has no scroll container to scroll",
            Self::NoBar => "The scroll container exposes no scroll bar that moves content",
            Self::CannotAim => "The element's position in its scroll container could not be read",
            Self::AtLimit => {
                "The scroll bar is already at its limit and the element is still off screen"
            }
            Self::NotRealised => "The element was still off screen after the scroll was attempted",
            Self::TargetHidden => "The element is hidden and cannot be scrolled into view",
            Self::BoundsNotProvable => {
                "The element is on screen but its position cannot be proved to a pointer"
            }
            Self::VisibilityUnknown => {
                "The element's visibility could not be proved, so no scroll was attempted"
            }
        }
    }
}

fn failure(cause: Cause, tried: &[&str]) -> AdapterError {
    let code = if cause == Cause::NoContainer {
        ErrorCode::ActionNotSupported
    } else {
        ErrorCode::ActionFailed
    };
    AdapterError::new(code, cause.message())
        .with_details(json!({
            "kind": "scroll_into_view",
            "cause": cause.name(),
            "rungs_tried": tried,
            "physical_delivery_started": false,
        }))
        .with_disposition(DeliverySemantics::not_delivered())
}

/// Whether the target has no position of its own while a sibling in the same
/// scroll container does and the container's viewport is known: the toolkit
/// places the rows it draws and leaves the others unplaced, so the target is
/// out of view and the sibling says how far.
fn placed_by_sibling(geometry: &Geometry) -> bool {
    usable(geometry.target).is_none()
        && geometry.neighbour.is_some()
        && usable(geometry.container).is_some()
}

#[derive(Debug, Clone, Copy)]
enum After {
    ScrollTo,
    Bar(Aimed),
}

#[derive(Debug, Clone, Copy)]
struct Aimed {
    axis: Axis,
    extents: Option<Extents>,
    tries: usize,
}

#[derive(Debug)]
enum Phase {
    Start,
    Viewing,
    Placing,
    Toolkit,
    ScrollTo,
    FirstGeometry,
    FindBar {
        axes: Vec<Axis>,
        at: usize,
    },
    Probing {
        axes: Vec<Axis>,
        at: usize,
        extents: Option<Extents>,
    },
    BarGeometry(Aimed),
    BarRange(Aimed, Geometry),
    Writing(Aimed),
    Watching {
        began: Duration,
        then: After,
    },
    Pausing {
        began: Duration,
        then: After,
    },
    Finished,
}

pub(crate) struct Scroller {
    phase: Phase,
    lease: Duration,
    delivered: bool,
    tried: Vec<&'static str>,
    cause: Cause,
    rungs: std::slice::Iter<'static, Rung>,
    stopped_bar: Cause,
}

impl Scroller {
    pub(crate) fn new(lease: Duration) -> Self {
        Self {
            phase: Phase::Start,
            lease,
            delivered: false,
            tried: Vec::new(),
            cause: Cause::NoRoute,
            rungs: [].iter(),
            stopped_bar: Cause::NoBar,
        }
    }

    pub(crate) fn step(&mut self, reply: Reply, now: Duration) -> Request {
        if let Reply::Failed(error) = reply {
            return self.fail(error);
        }
        match (std::mem::replace(&mut self.phase, Phase::Finished), reply) {
            (Phase::Start, Reply::Start) => self.ask(Phase::Viewing, Request::View),
            (Phase::Viewing, Reply::View(view)) => self.after_view(view),
            (Phase::Placing, Reply::Geometry(geometry)) => {
                if placed_by_sibling(&geometry) {
                    self.ask(Phase::Toolkit, Request::Toolkit)
                } else {
                    Request::Done(Err(failure(Cause::BoundsNotProvable, &[])))
                }
            }
            (Phase::Toolkit, Reply::Toolkit(toolkit)) => {
                self.rungs = rungs_for(&toolkit).iter();
                self.begin_rung()
            }
            (Phase::ScrollTo, Reply::Scrolled(false)) => self.stopped(Cause::NoRoute),
            (Phase::ScrollTo, Reply::Scrolled(true)) => {
                self.delivered = true;
                self.watch(now, After::ScrollTo)
            }
            (Phase::FirstGeometry, Reply::Geometry(first)) => {
                let axes = if usable(first.target).is_some() {
                    vec![axis_of(first.target, first.container.or(first.frame))]
                } else {
                    vec![Axis::Vertical, Axis::Horizontal]
                };
                self.stopped_bar = Cause::NoBar;
                let first_axis = axes[0];
                self.ask(Phase::FindBar { axes, at: 0 }, Request::FindBar(first_axis))
            }
            (Phase::FindBar { axes, at }, Reply::Bar(BarFound::Found { extents })) => {
                self.ask(Phase::Probing { axes, at, extents }, Request::Range)
            }
            (Phase::FindBar { axes, at }, Reply::Bar(BarFound::Missing { container })) => {
                self.stopped_bar = if container {
                    Cause::NoBar
                } else {
                    Cause::NoContainer
                };
                self.next_axis(axes, at)
            }
            (Phase::Probing { axes, at, extents }, Reply::Range(range)) => {
                if range.is_some() {
                    let aimed = Aimed {
                        axis: axes[at],
                        extents,
                        tries: 0,
                    };
                    self.ask(Phase::BarGeometry(aimed), Request::Geometry)
                } else {
                    self.stopped_bar = Cause::NoBar;
                    self.next_axis(axes, at)
                }
            }
            (Phase::BarGeometry(aimed), Reply::Geometry(geometry)) => {
                self.ask(Phase::BarRange(aimed, geometry), Request::Range)
            }
            (Phase::BarRange(aimed, geometry), Reply::Range(range)) => {
                self.aim(aimed, geometry, range)
            }
            (Phase::Writing(aimed), Reply::Written) => {
                self.delivered = true;
                self.watch(now, After::Bar(aimed))
            }
            (Phase::Watching { began, then }, Reply::Observed(seen)) => {
                self.judge_look(began, then, seen, now)
            }
            (Phase::Pausing { began, then }, Reply::Paused) => {
                self.ask(Phase::Watching { began, then }, Request::Observe)
            }
            _ => Request::Done(Err(AdapterError::internal(
                "the scroll machine received a reply it did not ask for",
            ))),
        }
    }

    fn ask(&mut self, phase: Phase, request: Request) -> Request {
        self.phase = phase;
        request
    }

    fn fail(&mut self, error: AdapterError) -> Request {
        Request::Done(Err(if self.delivered {
            error.with_disposition(DeliverySemantics::uncertain())
        } else {
            error
        }))
    }

    fn after_view(&mut self, view: View) -> Request {
        if view.window_minimized {
            return Request::Done(Err(refusal(FocusCause::WindowHidden)));
        }
        if view.offscreen == Some(true) {
            return self.ask(Phase::Toolkit, Request::Toolkit);
        }
        if view.hidden {
            return Request::Done(Err(failure(Cause::TargetHidden, &[])));
        }
        if view.bounds_provable {
            return Request::Done(if view.offscreen.is_none() {
                Err(failure(Cause::VisibilityUnknown, &[]))
            } else {
                Ok(false)
            });
        }
        self.ask(Phase::Placing, Request::Geometry)
    }

    fn begin_rung(&mut self) -> Request {
        let Some(rung) = self.rungs.next().copied() else {
            let error = failure(self.cause, &self.tried);
            return Request::Done(Err(if self.delivered {
                error.with_disposition(DeliverySemantics::delivered_unverified())
            } else {
                error
            }));
        };
        self.tried.push(rung.name());
        match rung {
            Rung::ScrollTo => self.ask(Phase::ScrollTo, Request::ScrollTo),
            Rung::BarValue => self.ask(Phase::FirstGeometry, Request::Geometry),
        }
    }

    fn stopped(&mut self, cause: Cause) -> Request {
        self.cause = self.cause.max(cause);
        self.begin_rung()
    }

    fn next_axis(&mut self, axes: Vec<Axis>, at: usize) -> Request {
        match axes.get(at + 1).copied() {
            Some(axis) => self.ask(Phase::FindBar { axes, at: at + 1 }, Request::FindBar(axis)),
            None => self.stopped(self.stopped_bar),
        }
    }

    fn aim(&mut self, aimed: Aimed, geometry: Geometry, range: Option<BarRange>) -> Request {
        let Some(range) = range else {
            return self.stopped(Cause::NoBar);
        };
        let viewport = [geometry.container, aimed.extents, geometry.frame]
            .into_iter()
            .find_map(usable);
        let aim = viewport.and_then(|viewport| {
            aim_for(geometry.target, geometry.neighbour, aimed.axis, viewport)
        });
        let (Some(viewport), Some(aim)) = (viewport, aim) else {
            return self.stopped(Cause::CannotAim);
        };
        match next_value(range, viewport, aimed.axis, aim) {
            Step::AtLimit => self.stopped(Cause::AtLimit),
            Step::Write(value) => self.ask(Phase::Writing(aimed), Request::Write(value)),
        }
    }

    fn watch(&mut self, now: Duration, then: After) -> Request {
        self.ask(Phase::Watching { began: now, then }, Request::Observe)
    }

    fn judge_look(
        &mut self,
        began: Duration,
        then: After,
        seen: Option<bool>,
        now: Duration,
    ) -> Request {
        if seen == Some(false) {
            return Request::Done(Ok(self.delivered));
        }
        let spent = now.saturating_sub(began);
        let left = OBSERVE_WINDOW
            .saturating_sub(spent)
            .min(self.lease.saturating_sub(now));
        if !left.is_zero() {
            return self.ask(
                Phase::Pausing { began, then },
                Request::Pause(POLL_INTERVAL.min(left)),
            );
        }
        match then {
            After::ScrollTo => self.stopped(Cause::NotRealised),
            After::Bar(aimed) if aimed.tries + 1 < MAX_WRITES => {
                let again = Aimed {
                    tries: aimed.tries + 1,
                    ..aimed
                };
                self.ask(Phase::BarGeometry(again), Request::Geometry)
            }
            After::Bar(_) => self.stopped(Cause::NotRealised),
        }
    }
}

#[cfg(test)]
#[path = "scroll_machine_tests.rs"]
mod tests;
