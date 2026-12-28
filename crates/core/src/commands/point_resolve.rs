use crate::{
    AdapterError, AppError, Deadline, DeliverySemantics, DisplayInfo, ErrorCode, Point,
    actionability, adapter::PlatformAdapter, commands::helpers::load_ref_entry,
    context::CommandContext,
};

#[derive(Clone, Copy)]
pub(crate) struct PointResolveArgs<'a> {
    pub ref_id: Option<&'a str>,
    pub xy: Option<(f64, f64)>,
    pub missing_input_message: &'a str,
    pub focuses_window: bool,
}

pub(crate) struct ResolvedPoint {
    pub point: Point,
    pub focused: bool,
    pub source_entry: Option<crate::RefEntry>,
    pub bounds_hash: Option<u64>,
    pub handle: Option<crate::NativeHandle>,
}

pub(crate) fn require_cursor_policy(
    context: &CommandContext,
    command: &str,
) -> Result<(), AppError> {
    Ok(context
        .physical_input_policy()
        .require(crate::Effect::CursorMove, command)?)
}

/// Refuses a pointer gesture the session cannot deliver before any target is
/// resolved, so the refusal is immediate and nothing is sent.
pub(crate) fn require_pointer_capability(adapter: &dyn PlatformAdapter) -> Result<(), AppError> {
    match adapter.physical_pointer_refusal() {
        Some(error) => Err(error.into()),
        None => Ok(()),
    }
}

/// Resolves a pointer target ref without falling back across a destroyed
/// element token, so pointer mutations never rebind to a same-predicate
/// lookalike elsewhere in the window.
pub(crate) fn resolve_pinned_ref(
    adapter: &dyn PlatformAdapter,
    entry: &crate::RefEntry,
    deadline: crate::Deadline,
    lease: Option<&crate::InteractionLease>,
) -> Result<crate::NativeHandle, AdapterError> {
    deadline.ensure_remaining()?;
    if crate::refs::ref_identity::element_token(entry).is_some() {
        let handle = adapter.resolve_element_strict(entry, deadline)?;
        crate::actionability::live::verify_grid_cell_handle(adapter, entry, &handle, deadline)?;
        return Ok(handle);
    }
    crate::refs::resolve_saved_ref::resolve_saved_ref(adapter, entry, deadline, lease)
}

pub(crate) fn resolve_point_from_ref_or_xy_with_context(
    args: PointResolveArgs<'_>,
    adapter: &dyn PlatformAdapter,
    context: &CommandContext,
    deadline: Deadline,
    lease: &crate::InteractionLease,
) -> Result<ResolvedPoint, AppError> {
    if let Some(ref_id) = args.ref_id {
        let entry = load_ref_entry(ref_id, context)?;
        let handle = resolve_pinned_ref(adapter, &entry, deadline, Some(lease))?;
        let bounds = adapter
            .get_element_bounds(&handle, deadline)?
            .ok_or_else(|| AppError::invalid_input(format!("Element {ref_id} has no bounds")))?;
        let point = Point {
            x: bounds.x + bounds.width / 2.0,
            y: bounds.y + bounds.height / 2.0,
        };
        require_point_on_display(adapter, &point, deadline)?;
        actionability::require_receives_events(&handle, point.clone(), adapter, deadline)?;
        return Ok(ResolvedPoint {
            point,
            focused: false,
            source_entry: Some(entry),
            bounds_hash: bounds.bounds_hash(),
            handle: Some(handle),
        });
    }
    if let Some((x, y)) = args.xy {
        require_point_on_display(adapter, &Point { x, y }, deadline)?;
        return Ok(ResolvedPoint {
            point: Point { x, y },
            focused: false,
            source_entry: None,
            bounds_hash: None,
            handle: None,
        });
    }
    Err(AppError::invalid_input(args.missing_input_message))
}

pub(crate) fn focus_for_physical_input(
    entry: Option<&crate::RefEntry>,
    adapter: &dyn PlatformAdapter,
    context: &CommandContext,
    lease: &crate::InteractionLease,
) -> Result<bool, AppError> {
    let Some(entry) = entry else { return Ok(false) };
    if !context.physical_input_policy().allow_focus_steal {
        return Ok(false);
    }
    crate::actions::headed_focus::focus_entry_window(entry, adapter, context, lease)
}

pub(crate) fn point_on_any_display(point: &Point, displays: &[DisplayInfo]) -> bool {
    displays
        .iter()
        .any(|display| display.bounds.contains(point))
}

/// Refuses a pointer aim outside every display before any input is sent. A
/// platform that cannot list its displays leaves the aim unchecked, because
/// only a proven absence from every display refuses.
pub(crate) fn require_point_on_display(
    adapter: &dyn PlatformAdapter,
    point: &Point,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    let Ok(displays) = adapter.list_displays(deadline) else {
        return Ok(());
    };
    if displays.is_empty() || point_on_any_display(point, &displays) {
        return Ok(());
    }
    Err(AdapterError::new(
        ErrorCode::ActionFailed,
        format!(
            "The pointer aim ({}, {}) is outside every display, so no pointer can be there",
            point.x, point.y
        ),
    )
    .with_suggestion(
        "Aim inside a display listed by `list-displays`, or scroll the element into view first.",
    )
    .with_disposition(DeliverySemantics::not_delivered()))
}

#[cfg(test)]
#[path = "point_resolve_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "point_display_tests.rs"]
mod display_tests;
