use std::time::Duration;

use agent_desktop_core::{AdapterError, Deadline};
use futures_util::stream;
use futures_util::stream::StreamExt;
use zbus::Connection;

use super::scroll_wrap::{Orientation, Site};
use crate::system::{ACCESSIBLE_INTERFACE, SharedBus, within};
use crate::tree::placement::extents::aimable;
use crate::tree::placement::offscreen::usable;
use crate::tree::properties::toolkit_id::ToolkitId;
use crate::tree::vocabulary::role_numbers::SCROLL_BAR;
use crate::tree::vocabulary::states::{HORIZONTAL, StateBits, VERTICAL};
use crate::tree::{AtspiElement, Extents, list_children};

/// How long a scroll is watched for before it is judged not to have moved the
/// target. A `Value` write to the Files scroll bar realised its virtualised
/// rows about 1.3 s later (L23-24) and a write to a GTK3 scrolled window's
/// bar 0.53 s later (L27-4), so a read at 0.6 s would call a working write a
/// failure.
pub(crate) const OBSERVE_WINDOW: Duration = Duration::from_millis(2_000);

/// The gap between two looks at the target while a scroll is watched.
pub(crate) const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// The most `Value` writes one call makes while the target stays off screen.
pub(crate) const MAX_WRITES: usize = 4;

/// One way of asking a toolkit to bring a node into view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rung {
    ScrollTo,
    BarValue,
}

impl Rung {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::ScrollTo => "scroll_to",
            Self::BarValue => "scroll_bar_value",
        }
    }
}

const SCROLL_TO_THEN_BAR: &[Rung] = &[Rung::ScrollTo, Rung::BarValue];
const BAR_ONLY: &[Rung] = &[Rung::BarValue];

/// L41-24: do not move content when its viewport is not contained on one display:
/// reaching the scrollbar limit then cannot establish target visibility.
pub(crate) fn viewport_clipped(placed: &crate::tree::placement::Placement) -> bool {
    let (Some(rect), Some(window), Some(displays)) =
        (placed.container, placed.x11, &placed.displays)
    else {
        return false;
    };
    if !aimable(rect)
        || displays.is_empty()
        || displays.iter().any(|d| d.width <= 0 || d.height <= 0)
    {
        return false;
    }
    let Some(crate::tree::placement::transform::Transform::Calibrated(calibration)) =
        placed.transform
    else {
        return false;
    };
    let Some(scaled) = calibration.scale().scale_rect(rect) else {
        return false;
    };
    let (rect_x, rect_y) = (i64::from(scaled.x), i64::from(scaled.y));
    let (rect_width, rect_height) = (i64::from(scaled.width), i64::from(scaled.height));
    let x = rect_x + i64::from(window.client_origin.0) + i64::from(window.shadow.0);
    let y = rect_y + i64::from(window.client_origin.1) + i64::from(window.shadow.1);
    !displays.iter().any(|d| {
        x >= i64::from(d.x)
            && y >= i64::from(d.y)
            && x + rect_width <= i64::from(d.x) + i64::from(d.width)
            && y + rect_height <= i64::from(d.y) + i64::from(d.height)
    })
}

/// The rungs worth trying on a toolkit, in order. `Component.ScrollTo`
/// answers false for every GTK call measured (L27-5), so GTK goes straight to
/// the bar; Chromium's `ScrollTo` moved the page (L27-5). Qt answers
/// `UnknownObject` to `ScrollTo` and exposes no bar, so both rungs end in a
/// refusal there, tried rather than assumed. A toolkit nobody measured gets
/// both rungs.
pub(crate) fn rungs_for(toolkit: &ToolkitId) -> &'static [Rung] {
    match toolkit.name.as_deref() {
        Some(name) if name.eq_ignore_ascii_case("gtk") => BAR_ONLY,
        _ => SCROLL_TO_THEN_BAR,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Axis {
    Vertical,
    Horizontal,
}

/// A scroll bar's range, in the pixels a toolkit adjustment counts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BarRange {
    pub(crate) min: f64,
    pub(crate) max: f64,
    pub(crate) current: f64,
}

/// Where the target is, as far as it can be told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Aim {
    /// The target's own rectangle in window coordinates.
    Rect(Extents),
    /// The target has no position; it sits `delta` places after (positive) or
    /// before a sibling that is showing. `unit` is that sibling's length along
    /// the axis and `anchor` how far its start is from the viewport start.
    Index {
        delta: i64,
        unit: Option<i64>,
        anchor: i64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Step {
    Write(f64),
    AtLimit,
}

fn start_of(rect: Extents, axis: Axis) -> i64 {
    match axis {
        Axis::Vertical => i64::from(rect.y),
        Axis::Horizontal => i64::from(rect.x),
    }
}

fn length_of(rect: Extents, axis: Axis) -> i64 {
    match axis {
        Axis::Vertical => i64::from(rect.height),
        Axis::Horizontal => i64::from(rect.width),
    }
}

fn gap_past(rect: Extents, around: Extents, axis: Axis) -> i64 {
    let (start, length) = (start_of(rect, axis), length_of(rect, axis));
    let (from, span) = (start_of(around, axis), length_of(around, axis));
    (start - (from + span)).max(from - (start + length))
}

/// The axis the target is off along: horizontal only when it clears the
/// viewport sideways while overlapping it vertically.
pub(crate) fn axis_of(target: Option<Extents>, viewport: Option<Extents>) -> Axis {
    let (Some(target), Some(viewport)) = (usable(target), usable(viewport)) else {
        return Axis::Vertical;
    };
    let sideways = gap_past(target, viewport, Axis::Horizontal) > 0;
    let vertically = gap_past(target, viewport, Axis::Vertical) > 0;
    if sideways && !vertically {
        Axis::Horizontal
    } else {
        Axis::Vertical
    }
}

/// Where the target is, from its own rectangle when it has one and otherwise
/// from a sibling that is showing and how many places apart they are.
pub(crate) fn aim_for(
    target: Option<Extents>,
    neighbour: Option<(i64, Extents)>,
    axis: Axis,
    viewport: Extents,
) -> Option<Aim> {
    if let Some(target) = usable(target) {
        return Some(Aim::Rect(target));
    }
    let (delta, sibling) = neighbour?;
    let unit = length_of(sibling, axis);
    Some(Aim::Index {
        delta,
        unit: (unit > 0).then_some(unit),
        anchor: start_of(sibling, axis) - start_of(viewport, axis),
    })
}

/// The value to write so the target's start meets the viewport's start,
/// clamped to the bar's range, or `AtLimit` when the write would not move the
/// bar. A target with no position moves by its sibling distance in units, or
/// by one viewport page when the unit is unknown.
pub(crate) fn next_value(range: BarRange, viewport: Extents, axis: Axis, aim: Aim) -> Step {
    let page = length_of(viewport, axis);
    let travel = match aim {
        Aim::Rect(target) => start_of(target, axis) - start_of(viewport, axis),
        Aim::Index {
            delta,
            unit: Some(unit),
            anchor,
        } if unit > 0 => delta.saturating_mul(unit).saturating_add(anchor),
        Aim::Index { delta, .. } => delta.signum().saturating_mul(page),
    };
    let wanted = (range.current + travel as f64).clamp(range.min, range.max);
    if (wanted - range.current).abs() < 0.5 {
        Step::AtLimit
    } else {
        Step::Write(wanted)
    }
}

const MAX_NODES: usize = 2_000;
const IN_FLIGHT: usize = 48;

/// The nodes of one window met breadth first, each remembering what it hangs
/// from, and which of them is the target.
pub(crate) struct Crawl {
    pub(crate) nodes: Vec<(AtspiElement, Option<usize>, u32)>,
    pub(crate) target: Option<usize>,
}

fn same(element: &AtspiElement, bus: &str, path: &str) -> bool {
    element.bus_name() == bus && element.path() == path
}

pub(crate) async fn role_of(connection: &Connection, element: &AtspiElement) -> u32 {
    let reply = connection
        .call_method(
            Some(element.bus_name()),
            element.path(),
            Some(ACCESSIBLE_INTERFACE),
            "GetRole",
            &(),
        )
        .await;
    reply
        .ok()
        .and_then(|message| message.body().deserialize::<u32>().ok())
        .unwrap_or(0)
}

pub(crate) async fn orientation_of(connection: &Connection, bar: &AtspiElement) -> Orientation {
    let reply = connection
        .call_method(
            Some(bar.bus_name()),
            bar.path(),
            Some(ACCESSIBLE_INTERFACE),
            "GetState",
            &(),
        )
        .await;
    let words = reply
        .ok()
        .and_then(|message| message.body().deserialize::<Vec<u32>>().ok())
        .unwrap_or_default();
    let states = StateBits::new(&words);
    if states.has(VERTICAL) {
        Orientation::Vertical
    } else if states.has(HORIZONTAL) {
        Orientation::Horizontal
    } else {
        Orientation::Unknown
    }
}

async fn crawl_window(
    connection: &Connection,
    root: &AtspiElement,
    target: &AtspiElement,
) -> Crawl {
    let mut crawl = Crawl {
        nodes: vec![(root.address(), None, 0)],
        target: same(target, root.bus_name(), root.path()).then_some(0),
    };
    let mut frontier = vec![0usize];
    while !frontier.is_empty() && crawl.nodes.len() < MAX_NODES {
        let listings: Vec<_> = stream::iter(frontier.iter().map(|&index| {
            let address = crawl.nodes[index].0.clone();
            async move {
                list_children(connection, &address)
                    .await
                    .unwrap_or_default()
            }
        }))
        .buffered(IN_FLIGHT)
        .collect()
        .await;
        let mut fresh: Vec<(usize, AtspiElement)> = frontier
            .iter()
            .zip(listings)
            .flat_map(|(&parent, children)| {
                children
                    .into_iter()
                    .map(move |(bus, path)| (parent, AtspiElement::new(bus, path, root.pid())))
            })
            .collect();
        fresh.truncate(MAX_NODES - crawl.nodes.len());
        let roles: Vec<u32> =
            stream::iter(fresh.iter().map(|(_, child)| role_of(connection, child)))
                .buffered(IN_FLIGHT)
                .collect()
                .await;
        frontier = Vec::with_capacity(fresh.len());
        for ((parent, child), role) in fresh.into_iter().zip(roles) {
            let index = crawl.nodes.len();
            if same(target, child.bus_name(), child.path()) {
                crawl.target = Some(index);
            }
            crawl.nodes.push((child, Some(parent), role));
            frontier.push(index);
        }
    }
    crawl
}

impl Crawl {
    pub(crate) fn of(
        bus: &SharedBus,
        root: &AtspiElement,
        target: &AtspiElement,
        deadline: Deadline,
    ) -> Result<Self, AdapterError> {
        let connection = bus.get(deadline)?;
        within(deadline, async {
            Ok(crawl_window(connection.inner(), root, target).await)
        })
    }

    /// Every node as a site, the scroll bars with the way they run.
    pub(crate) fn sites(
        &self,
        bus: &SharedBus,
        deadline: Deadline,
    ) -> Result<Vec<Site>, AdapterError> {
        let connection = bus.get(deadline)?;
        within(deadline, async {
            let bars: Vec<Orientation> =
                stream::iter(self.nodes.iter().map(|(address, _, role)| {
                    let connection = connection.inner();
                    async move {
                        if *role == SCROLL_BAR {
                            Some(orientation_of(connection, address).await)
                        } else {
                            None
                        }
                    }
                }))
                .buffered(IN_FLIGHT)
                .collect::<Vec<_>>()
                .await
                .into_iter()
                .map(|way| way.unwrap_or(Orientation::Unknown))
                .collect();
            Ok(self
                .nodes
                .iter()
                .zip(bars)
                .map(|((_, parent, role), way)| Site {
                    parent: *parent,
                    bar: (*role == SCROLL_BAR).then_some(way),
                })
                .collect())
        })
    }
}
