//! A click at a window-relative point delivered through UI Automation
//! only: no synthetic input, no pointer move, no focus change.
//! The live window frame places the point, the element under it must belong to
//! the target window's process and top-level window, and the element or a near
//! ancestor takes the same click chain as `click <ref>`. A click whose element,
//! or near ancestor, shows a menu, opens a popup or opens a dialog is refused
//! unsent when the policy does not allow taking the foreground.

use agent_desktop_core::{
    AdapterError, Deadline, ErrorCode, InteractionPolicy, MouseEvent, OperationReport, covered,
};

#[cfg(target_os = "windows")]
pub(crate) fn click_window(
    window_id: &str,
    event: MouseEvent,
    policy: InteractionPolicy,
    deadline: Deadline,
) -> Result<OperationReport, AdapterError> {
    live::click(window_id, event, policy, deadline)
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn click_window(
    _window_id: &str,
    _event: MouseEvent,
    _policy: InteractionPolicy,
    _deadline: Deadline,
) -> Result<OperationReport, AdapterError> {
    Err(AdapterError::not_supported("mouse_click_for_window"))
}

/// The two opinions about the window that owns a screen point: what UI
/// Automation's hit element reports, and what Win32's `WindowFromPoint`
/// reports. WPF, WinUI and Chromium content hosts one tree in one native
/// window, so its UI Automation hit has no window handle of its own.
#[derive(Debug, Clone, Copy)]
struct HitIdentity {
    uia_pid: Option<u32>,
    uia_root: Option<isize>,
    win32_root: Option<isize>,
    win32_pid: Option<u32>,
}

fn admit_hit(
    identity: HitIdentity,
    target_pid: u32,
    target_hwnd: isize,
) -> Result<(), AdapterError> {
    if identity.uia_pid.is_some_and(|pid| pid != target_pid) {
        return Err(covered(
            "Another application's window covers this point of the window",
        ));
    }
    if identity.uia_root.is_some_and(|root| root != target_hwnd) {
        return Err(covered("Another window covers this point of the window"));
    }
    if identity.win32_root.is_some_and(|root| root != target_hwnd) {
        if identity.win32_pid.is_some_and(|pid| pid != target_pid) {
            return Err(covered(
                "Another application's window covers this point of the window",
            ));
        }
        return Err(covered("Another window covers this point of the window"));
    }
    let owned = identity.uia_pid == Some(target_pid)
        && (identity.uia_root == Some(target_hwnd)
            || (identity.uia_root.is_none() && identity.win32_root == Some(target_hwnd)));
    if owned {
        return Ok(());
    }
    Err(AdapterError::new(
        ErrorCode::ActionFailed,
        "The window at this point could not be established",
    )
    .with_suggestion("Read the window again, or click a ref from a fresh snapshot")
    .unsent())
}

#[cfg(target_os = "windows")]
mod live {
    use super::{HitIdentity, admit_hit};
    use crate::actions::click::{ClickActivationPolicy, click_steps, clickable};
    use crate::actions::foreground_effect::{
        WindowScope, WindowStep, gated, window_click_effect, window_step_of,
    };
    use crate::tree::automation::automation_client;
    use crate::tree::element::UIAElement;
    use crate::tree::hit_test::corroborate::{
        element_root_hwnd, pid_of_hwnd, window_from_point_root,
    };
    use crate::tree::walk::walker_source::parent_step;
    use agent_desktop_core::{
        Action, ActionResult, AdapterError, Deadline, ErrorCode, InteractionPolicy, MouseEvent,
        OperationReport, OperationTarget, WindowFilter, WindowInfo, find_actionable,
        nothing_actionable, require_plain_click, to_screen,
    };

    /// The element under the point, the element that takes the press, and the
    /// window both belong to.
    struct Located {
        hit: UIAElement,
        actionable: UIAElement,
        window: WindowScope,
        target: OperationTarget,
    }

    pub(super) fn click(
        window_id: &str,
        event: MouseEvent,
        policy: InteractionPolicy,
        deadline: Deadline,
    ) -> Result<OperationReport, AdapterError> {
        let located = locate(window_id, &event, deadline).map_err(AdapterError::unsent)?;
        let steps = gated(
            policy,
            window_click_effect(&located.hit, located.window, policy, deadline),
            || {
                click_steps(
                    &located.actionable,
                    policy,
                    deadline,
                    ClickActivationPolicy::RequireHeadedActivation,
                )
            },
        )?;
        Ok(OperationReport::new(
            ActionResult::from_execution(&Action::Click, steps),
            located.target,
        ))
    }

    fn locate(
        window_id: &str,
        event: &MouseEvent,
        deadline: Deadline,
    ) -> Result<Located, AdapterError> {
        require_plain_click(event)?;
        let window = live_window(window_id, deadline)?;
        let handle = crate::system::window::window_ops::parse_window_id(window_id)?;
        let frame = window.bounds.ok_or_else(|| {
            AdapterError::new(ErrorCode::WindowNotFound, "The window has no live frame")
        })?;
        let screen = to_screen(&frame, &event.point)?;
        deadline.ensure_remaining()?;
        let client = automation_client()?;
        let hit = client
            .element_from_point(uiautomation::types::Point::new(
                screen.x as i32,
                screen.y as i32,
            ))
            .map(UIAElement::from)
            .map_err(|_| {
                AdapterError::new(ErrorCode::ActionFailed, "No element answered at the point")
            })?;
        let walker = client.get_raw_view_walker().map_err(|_| {
            AdapterError::new(ErrorCode::ActionFailed, "No UI Automation tree walker")
        })?;
        let hit_pid = hit.0.get_process_id().ok().filter(|pid| *pid != 0);
        let hit_root = element_root_hwnd(&hit, &walker, deadline)
            .map_err(|_| AdapterError::new(ErrorCode::Timeout, "Window ancestry read expired"))?;
        let win32_root = window_from_point_root(&screen);
        let win32_pid = win32_root.and_then(pid_of_hwnd);
        admit_hit(
            HitIdentity {
                uia_pid: hit_pid,
                uia_root: hit_root,
                win32_root,
                win32_pid,
            },
            window.pid.into(),
            handle,
        )?;
        let window_scope = WindowScope {
            hwnd: handle,
            pid: window.pid.get(),
        };
        let element = find_actionable(
            hit.clone(),
            |element| {
                let inside = matches!(
                    window_step_of(element, window_scope),
                    WindowStep::Inside | WindowStep::Boundary
                );
                Ok(inside && clickable(element, deadline))
            },
            |element| match window_step_of(element, window_scope) {
                WindowStep::Inside => parent_step(&walker, element).map_err(|()| {
                    AdapterError::new(ErrorCode::ActionFailed, "Window ancestry read failed")
                        .unsent()
                }),
                WindowStep::Boundary | WindowStep::Outside | WindowStep::Unknown => Ok(None),
            },
        )?
        .ok_or_else(nothing_actionable)?;
        Ok(Located {
            hit,
            actionable: element,
            window: window_scope,
            target: OperationTarget::for_window(&window)?,
        })
    }

    fn live_window(window_id: &str, deadline: Deadline) -> Result<WindowInfo, AdapterError> {
        crate::system::window::window_ops::list_windows_live(
            &WindowFilter {
                focused_only: false,
                app: None,
            },
            deadline,
        )?
        .into_iter()
        .find(|window| window.id == window_id)
        .filter(|window| {
            window.state.minimized != Some(true) && window.state.visible != Some(false)
        })
        .ok_or_else(|| {
            AdapterError::new(
                ErrorCode::WindowNotFound,
                format!("Window {window_id} is not a live visible window"),
            )
        })
    }
}

#[cfg(test)]
#[path = "window_click_tests.rs"]
mod tests;
