use std::sync::Arc;

use agent_desktop_core::{AdapterError, Deadline, ElementState, LiveElement, NativeHandle};
use zbus::Connection;

use crate::system::display::session_capabilities::SessionCapabilities;

use super::live_read::live_judge::{
    judge_read, needs_parent_check, pointer_projection, retain_menu_object,
};
use super::live_read::live_offscreen::{
    global_position, placement, pointer_placement, transform_placement,
};
use super::live_read::live_project::{live_element, live_state, live_value};
use super::live_read::reader_scope::with_reader;
use super::observe::node_evidence::{NodeEvidence, read_evidence};
use super::placement::Placement;
use super::placement::visibility::settled_by_read;
use super::properties::field::ReadPurpose;
use super::resolve::resolve_errors::stopped_aware_timeout;
use super::{AtspiElement, Extents, atspi_element};
use crate::system::x11::{MonitorFault, PendingRead, X11Monitor};
use crate::system::{SharedBus, within};
use crate::tree::capabilities::inner_toggle::{INNER_TOGGLE_SCAN, is_container, is_inner_toggle};
use crate::tree::list_children;

pub(crate) struct BusReader<'a> {
    bus: &'a SharedBus,
    caps: Option<&'a Arc<SessionCapabilities>>,
    connection: &'a Connection,
    deadline: Deadline,
    purpose: ReadPurpose,
}

impl BusReader<'_> {
    pub(crate) fn read(&mut self, element: &AtspiElement) -> Result<NodeEvidence, AdapterError> {
        within(
            self.deadline,
            read_evidence(self.connection, element, self.purpose),
        )
    }

    pub(crate) fn native_tree(
        &mut self,
        element: &AtspiElement,
        deadline: Deadline,
    ) -> Result<super::Walk<super::ObservedRead>, AdapterError> {
        super::walk::walker::walk_native_tree(self.bus, element, deadline)
    }

    pub(crate) fn is_verified_shell(&mut self, element: &AtspiElement, deadline: Deadline) -> bool {
        crate::system::shell::is_shell_element(element)
            && crate::system::shell::identity::find_root(self.bus, deadline)
                .is_ok_and(|root| root.bus_name == element.bus_name())
    }

    pub(crate) fn top_levels(
        &mut self,
        element: &AtspiElement,
        deadline: Deadline,
    ) -> Result<Vec<AtspiElement>, AdapterError> {
        let root = AtspiElement::new(
            element.bus_name(),
            crate::system::REGISTRY_ROOT_PATH,
            element.pid(),
        );
        within(deadline, async {
            let children = super::list_children(self.connection, &root).await?;
            let mut windows = Vec::with_capacity(children.len());
            for (bus, path) in children {
                let pid = if bus == element.bus_name() {
                    element.pid()
                } else {
                    crate::system::process_id(self.connection, bus.clone())
                        .await
                        .1?
                };
                windows.push(AtspiElement::new(bus, path, pid));
            }
            Ok(windows)
        })
    }

    pub(crate) fn placement(&mut self, element: &AtspiElement, deadline: Deadline) -> Placement {
        self.caps.map_or_else(Placement::default, |caps| {
            placement(self.bus, caps, element, deadline)
        })
    }

    pub(crate) fn transform_placement(
        &mut self,
        element: &AtspiElement,
        deadline: Deadline,
    ) -> Placement {
        self.caps.map_or_else(Placement::default, |caps| {
            transform_placement(self.bus, caps, element, deadline)
        })
    }

    pub(crate) fn pointer_placement(
        &mut self,
        element: &AtspiElement,
        deadline: Deadline,
    ) -> Placement {
        self.caps.map_or_else(Placement::default, |caps| {
            pointer_placement(self.bus, caps, element, deadline)
        })
    }

    pub(crate) fn global_position(&mut self, element: &AtspiElement, deadline: Deadline) -> bool {
        global_position(self.bus, element, deadline)
    }
}

/// Reads the node a handle names once and maps what the read shows. An
/// application that left and a destroyed object are a settled `STALE_REF`; a
/// node that did not answer is a timeout, `APP_UNRESPONSIVE` when `/proc`
/// shows its process stopped.
pub(crate) fn read_live(
    reader: &mut BusReader<'_>,
    handle: &NativeHandle,
) -> Result<NodeEvidence, AdapterError> {
    let element = atspi_element(handle)?;
    let pid = element.frame().map_or_else(|| element.pid(), |f| f.pid());
    let outcome = reader.read(element);
    let lacks = outcome.as_ref().is_ok_and(needs_parent_check)
        && super::properties::absence::parent_lacks(reader.connection, element, reader.deadline);
    judge_read(outcome, lacks, pid).map_err(|error| stopped_aware_timeout(error, pid))
}

pub(crate) fn state_via(
    reader: &mut BusReader<'_>,
    handle: &NativeHandle,
    deadline: Deadline,
) -> Result<Option<ElementState>, AdapterError> {
    let node = read_live(reader, handle)?;
    let placed = if settled_by_read(&node.read) {
        Placement::default()
    } else {
        reader.placement(atspi_element(handle)?, deadline)
    };
    live_state(&node.read, &node.evidence, &placed).map(Some)
}

/// The one placement a live element needs, read only when the state or the
/// bounds want it: the state wants it unless the node read already settles
/// offscreen, the bounds want it unless the toolkit's extents are global.
pub(crate) fn element_via(
    reader: &mut BusReader<'_>,
    handle: &NativeHandle,
    deadline: Deadline,
) -> Result<LiveElement, AdapterError> {
    let node = read_live(reader, handle)?;
    let element = atspi_element(handle)?;
    super::surfaces::modal_gate::ensure_unblocked(reader, element, deadline)?;
    let global = reader.global_position(element, deadline);
    let placed = if global && settled_by_read(&node.read) {
        Placement::default()
    } else {
        reader.placement(element, deadline)
    };
    let mut live = live_element(&node.read, &node.evidence, &placed, global)?;
    inherit_inner_click(reader, element, &node.read, &mut live, deadline);
    closed_menu::reach_closed_menu_item(reader, element, &node.read, &placed.toolkit, &mut live);
    if element.is_menu_target() {
        let context = super::menu::menu_context::for_element(reader.bus, element, deadline)?;
        live = retain_menu_object(live, element, context);
    }
    Ok(live)
}

/// Records the click a container button inherits from the toggle it wraps,
/// so an action aimed at the container finds the action its click performs.
fn inherit_inner_click(
    reader: &mut BusReader<'_>,
    element: &AtspiElement,
    node: &crate::tree::ObservedRead,
    live: &mut LiveElement,
    deadline: Deadline,
) {
    let container = is_container(node.node.traits.role.present().copied(), &node.node.actions);
    if !container || !advertises_click(reader, element, deadline) {
        return;
    }
    let click = agent_desktop_core::actions::capability::CLICK;
    if !live.available_actions.iter().any(|action| action == click) {
        live.available_actions.push(click.to_owned());
    }
}

/// Whether the application answers a container button's click through a child
/// toggle. The children are listed once, inside the deadline, and the first
/// answer decides.
fn advertises_click(
    reader: &mut BusReader<'_>,
    element: &AtspiElement,
    deadline: Deadline,
) -> bool {
    let Ok(children) = within(deadline, async {
        list_children(reader.connection, element).await
    }) else {
        return false;
    };
    for (owner, path) in children.into_iter().take(INNER_TOGGLE_SCAN) {
        let mut child = AtspiElement::new(owner, path, element.pid());
        child.set_ancestry(crate::tree::element::ancestry::child(element, None));
        let Ok(node) = reader.read(&child) else {
            continue;
        };
        if is_inner_toggle(
            node.read.node.traits.role.present().copied(),
            &node.read.node.actions,
        ) {
            return true;
        }
    }
    false
}

pub(crate) fn pointer_via(
    reader: &mut BusReader<'_>,
    handle: &NativeHandle,
    deadline: Deadline,
) -> Result<agent_desktop_core::PointerObservation, AdapterError> {
    let node = read_live(reader, handle)?;
    let element = atspi_element(handle)?;
    let global = reader.global_position(element, deadline);
    let placed = if global && settled_by_read(&node.read) {
        Placement::default()
    } else {
        reader.placement(element, deadline)
    };
    pointer_projection(&node, &placed, global)
}

pub(crate) fn observe_pointer(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    handle: &NativeHandle,
    deadline: Deadline,
) -> Result<agent_desktop_core::PointerObservation, AdapterError> {
    with_reader(
        (bus, Some(caps)),
        handle,
        deadline,
        ReadPurpose::Bounds,
        |reader, handle| pointer_via(reader, handle, deadline),
    )
}

pub(crate) fn get_live_value(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    handle: &NativeHandle,
    deadline: Deadline,
) -> Result<Option<String>, AdapterError> {
    with_reader(
        (bus, Some(caps)),
        handle,
        deadline,
        ReadPurpose::Value,
        |reader, handle| live_value(&read_live(reader, handle)?.evidence),
    )
}

pub(crate) fn get_live_state(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    handle: &NativeHandle,
    deadline: Deadline,
) -> Result<Option<ElementState>, AdapterError> {
    with_reader(
        (bus, Some(caps)),
        handle,
        deadline,
        ReadPurpose::State,
        |reader, handle| state_via(reader, handle, deadline),
    )
}

pub(crate) fn get_live_element(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    handle: &NativeHandle,
    deadline: Deadline,
) -> Result<LiveElement, AdapterError> {
    with_reader(
        (bus, Some(caps)),
        handle,
        deadline,
        ReadPurpose::Element,
        |reader, handle| element_via(reader, handle, deadline),
    )
}

mod closed_menu;
pub(crate) mod live_caret;
pub(crate) mod live_judge;
pub(crate) mod live_offscreen;
pub(crate) mod live_project;
pub(crate) mod pointer_refusal;
mod popup_owner;
pub(crate) use pointer_refusal::get_element_bounds;
#[cfg(test)]
#[path = "live_menu_tests.rs"]
mod menu_tests;
pub(crate) mod reader_scope;

#[cfg(test)]
#[path = "live_popup_bounds_tests.rs"]
mod popup_bounds_tests;

#[cfg(test)]
#[path = "live_modal_tests.rs"]
mod modal_tests;

pub(crate) fn display_bounds(
    pending: PendingRead<Result<Vec<X11Monitor>, MonitorFault>>,
    deadline: Deadline,
) -> Option<Vec<Extents>> {
    match pending.finish(deadline) {
        Some(Ok(monitors)) => Some(monitors.into_iter().map(|monitor| monitor.bounds).collect()),
        _ => None,
    }
}
