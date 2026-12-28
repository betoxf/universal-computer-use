use std::sync::Arc;

use crate::system::display::session_capabilities::SessionCapabilities;
use agent_desktop_core::{
    AdapterError, Deadline, DeliverySemantics, ErrorCode, IdentifierEvidence, InteractionLease,
    InteractionPolicy, LocatorEvidence, LocatorField, LocatorRefEvidence, ObservationRequest,
    ObservationRoot, ObservationSource, ObservedSubtree, ObservedTree, SnapshotSurface,
    SurfaceOpening, WindowInfo,
};

use crate::system::tray::view::TrayView;
use crate::system::{SharedBus, bus::window_id};
use crate::tree::AtspiElement;

pub(crate) mod container;
pub(crate) mod detect;
pub(crate) mod extension;
pub(crate) mod hit;
pub(crate) mod identity;
pub(crate) mod kinds;
pub(crate) mod light;
pub(crate) mod live_state;
pub(crate) mod open;
pub(crate) mod search;

#[cfg(test)]
mod fake_tree;

const SUPPORT_BUDGET_MS: u64 = 1_000;

/// The shell kinds this session can present, as snapshot surfaces. The
/// answer comes from the shell's presence alone: finding each container
/// reads the shell tree, which the shell answers one call at a time, and a
/// container that is not open is no reason to hide its surface.
pub(crate) fn supported(bus: &SharedBus) -> Vec<SnapshotSurface> {
    let Ok(deadline) = Deadline::after(SUPPORT_BUDGET_MS) else {
        return Vec::new();
    };
    kinds::advertised(&detect::detect(bus, deadline))
}

/// The status session object with whether the shell's surfaces are offered,
/// and why not when they are not, from the detection `supported` runs.
pub(crate) fn with_support(bus: &SharedBus, mut surface: serde_json::Value) -> serde_json::Value {
    let fact = Deadline::after(SUPPORT_BUDGET_MS).map(|deadline| detect::detect(bus, deadline));
    if let (Some(fields), Ok(fact)) = (surface.as_object_mut(), fact) {
        fields.insert("shell_surfaces".to_owned(), support_of(&fact));
    }
    surface
}

pub(crate) fn support_of(fact: &detect::Fact) -> serde_json::Value {
    match fact {
        detect::Fact::Present => serde_json::json!({ "state": "offered" }),
        detect::Fact::Absent(why) => serde_json::json!({ "state": "absent", "detail": why }),
        detect::Fact::Unreadable(why) => {
            serde_json::json!({ "state": "unreadable", "detail": why })
        }
    }
}

/// The answer for a gnome-shell process that this session's accessibility
/// registry does not list: it belongs to another session, so it is not this
/// session's shell.
pub(crate) fn not_this_sessions_shell() -> AdapterError {
    identity::tree_absent("the shell process is not on this session's accessibility bus")
}

pub(crate) fn is_shell_process(pid: u32) -> bool {
    identity::is_shell_process(pid)
}

/// Whether the element belongs to the desktop shell rather than to an application.
pub(crate) fn is_shell_element(element: &AtspiElement) -> bool {
    identity::is_shell_owner(element.bus_name(), element.pid())
}

/// Whether the window is a shell content window.
pub(crate) fn is_shell_window(window: &WindowInfo) -> bool {
    window_id::decode(&window.id)
        .is_ok_and(|(bus_name, _)| identity::is_shell_owner(&bus_name, window.pid.get()))
}

fn unknown_kind_error(surface: SnapshotSurface) -> AdapterError {
    AdapterError::new(
        ErrorCode::InvalidArgs,
        format!(
            "'{}' is not a shell surface this desktop has",
            surface.as_str()
        ),
    )
    .with_suggestion("Use system-tray or action-center")
    .with_disposition(DeliverySemantics::not_delivered())
}

pub(crate) fn resolve_surface(
    bus: &SharedBus,
    surface: SnapshotSurface,
    deadline: Deadline,
) -> Result<WindowInfo, AdapterError> {
    let Some(kind) = kinds::kind_of(surface) else {
        return Err(unknown_kind_error(surface));
    };
    let (root, located) = open::container_of(bus, kind, deadline)?;
    open::window_info(kind, &root, &located)
}

pub(crate) fn open_surface(
    bus: &SharedBus,
    surface: SnapshotSurface,
    policy: InteractionPolicy,
    lease: &InteractionLease,
) -> Result<SurfaceOpening, AdapterError> {
    let Some(kind) = kinds::kind_of(surface) else {
        return Err(unknown_kind_error(surface));
    };
    if kind == kinds::ShellKind::Dock {
        return Err(AdapterError::new(
            ErrorCode::InvalidArgs,
            "The taskbar surface is not offered: no stock shell shows a dock",
        )
        .with_suggestion("Open system-tray or action-center instead")
        .with_disposition(DeliverySemantics::not_delivered()));
    }
    open::open(bus, kind, policy, lease)
        .map(|(window, how)| how.opening(presented_by_shell(window)))
}

/// A shell surface is a container inside the shell, which no window lookup
/// resolves, so its opening names the shell's process and carries no window
/// id: `snapshot --surface <kind>` reads it.
pub(crate) fn presented_by_shell(window: WindowInfo) -> WindowInfo {
    WindowInfo {
        id: String::new(),
        ..window
    }
}

pub(crate) fn observe_shell(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    window: &WindowInfo,
    request: &ObservationRequest,
) -> Result<ObservedTree, AdapterError> {
    hit::verify(bus, &window.id, request.deadline)?;
    let current = resolve_surface(bus, request.surface, request.deadline)?;
    if current.id != window.id {
        return Err(AdapterError::new(
            ErrorCode::WindowNotFound,
            "The shell surface changed before it could be observed",
        ));
    }
    let mut inner = request.clone();
    inner.surface = SnapshotSurface::Window;
    let root = ObservationRoot::Window(window);
    if kinds::kind_of(request.surface) == Some(kinds::ShellKind::Tray) {
        let view = crate::system::tray::view::read(request.deadline)?;
        return logical_tree(&view, window, request.surface);
    }
    crate::tree::observe_tree(bus, caps, root, &inner)
}

pub(crate) fn logical_tree(
    view: &TrayView,
    window: &WindowInfo,
    surface: SnapshotSurface,
) -> Result<ObservedTree, AdapterError> {
    let evidence = LocatorEvidence {
        role: LocatorField::Known("group".to_owned()),
        name: LocatorField::Known("System tray".to_owned()),
        description: LocatorField::Absent,
        value: LocatorField::Absent,
        identifiers: IdentifierEvidence::absent(),
        states: LocatorField::Known(Vec::new()),
        ref_evidence: LocatorRefEvidence {
            bounds: LocatorField::Absent,
            window_bounds: LocatorField::Absent,
            available_actions: LocatorField::Known(Vec::new()),
            descriptors: Default::default(),
        },
    };
    ObservedTree::from_roots(
        vec![ObservedSubtree::new(evidence, view.subtrees(), true, None)],
        ObservationSource::from_root(&ObservationRoot::Window(window), surface),
        Default::default(),
        true,
    )
}
