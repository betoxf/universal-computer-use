//! Corroborates the desktop's real keyboard owner against the element's own
//! host window before synthetic keys are posted.
//!
//! UIA answers `HasKeyboardFocus` from the provider's own state, which a target
//! process controls. The element's expected host root is resolved through UIA
//! first, and only then is one native-only Win32 snapshot taken: the foreground
//! window, the explicit foreground thread's focus, that focus window's own
//! process instance, and the foreground again to prove it did not move. A
//! delivery is licensed only when the focused window is inside the element's
//! own root and every report names the verified process instance.

use agent_desktop_core::{Deadline, ProcessIdentity};

use crate::tree::element::UIAElement;

/// One native-only read of the desktop's foreground and keyboard focus. Every
/// field comes from Win32 after the last UIA call, so a provider cannot move
/// focus while it is being walked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct KeyboardOwnerSnapshot {
    pub(crate) foreground_before: Option<isize>,
    pub(crate) foreground_after: Option<isize>,
    pub(crate) foreground_thread: Option<u32>,
    pub(crate) foreground_process: Option<u32>,
    pub(crate) hosted_process: Option<u32>,
    pub(crate) foreground_root: Option<isize>,
    pub(crate) foreground_instance_matches: bool,
    pub(crate) hosted_instance_matches: bool,
    pub(crate) focus_window: Option<isize>,
    pub(crate) focus_process: Option<u32>,
    pub(crate) focus_root: Option<isize>,
    pub(crate) focus_instance_matches: bool,
    pub(crate) active_root_matches_foreground: bool,
}

/// The verdict on whether the element's own window holds the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyboardOwnerState {
    Verified,
    NoForeground,
    ForegroundChanged,
    ForegroundUnreadable,
    ForeignForeground,
    InstanceMismatch,
    ForegroundOutsideElementWindow,
    ActiveWindowOutsideForeground,
    NoKeyboardFocus,
    FocusUnreadable,
    ForeignFocus,
    FocusOutsideElementWindow,
}

impl KeyboardOwnerState {
    pub(crate) fn is_verified(self) -> bool {
        self == Self::Verified
    }
}

/// The single decision over one native snapshot: the foreground belongs to the
/// verified process instance and stays put, the explicitly reported keyboard
/// focus belongs to that same instance, and both the foreground and the focus
/// window are rooted at the element's expected host window. A hosted frame is
/// foreground-owned when `hosted_application_pid` names the target instance,
/// while the focused child must still be the target's own.
pub(crate) fn keyboard_owner_state(
    target_pid: u32,
    expected_root: isize,
    snapshot: &KeyboardOwnerSnapshot,
) -> KeyboardOwnerState {
    let Some(foreground) = snapshot.foreground_before else {
        return KeyboardOwnerState::NoForeground;
    };
    if snapshot.foreground_after != Some(foreground) {
        return KeyboardOwnerState::ForegroundChanged;
    }
    if snapshot.foreground_thread.is_none()
        || (snapshot.foreground_process.is_none() && snapshot.hosted_process.is_none())
    {
        return KeyboardOwnerState::ForegroundUnreadable;
    }
    let native_owned =
        snapshot.foreground_process == Some(target_pid) && snapshot.foreground_instance_matches;
    let hosted_owned =
        snapshot.hosted_process == Some(target_pid) && snapshot.hosted_instance_matches;
    if !native_owned && !hosted_owned {
        return if snapshot.foreground_process == Some(target_pid)
            || snapshot.hosted_process == Some(target_pid)
        {
            KeyboardOwnerState::InstanceMismatch
        } else {
            KeyboardOwnerState::ForeignForeground
        };
    }
    let Some(foreground_root) = snapshot.foreground_root else {
        return KeyboardOwnerState::ForegroundUnreadable;
    };
    if foreground_root != expected_root {
        return KeyboardOwnerState::ForegroundOutsideElementWindow;
    }
    if !snapshot.active_root_matches_foreground {
        return KeyboardOwnerState::ActiveWindowOutsideForeground;
    }
    if snapshot.focus_window.is_none() {
        return KeyboardOwnerState::NoKeyboardFocus;
    }
    let Some(focus_process) = snapshot.focus_process else {
        return KeyboardOwnerState::FocusUnreadable;
    };
    if focus_process != target_pid {
        return KeyboardOwnerState::ForeignFocus;
    }
    if !snapshot.focus_instance_matches {
        return KeyboardOwnerState::InstanceMismatch;
    }
    let Some(focus_root) = snapshot.focus_root else {
        return KeyboardOwnerState::FocusUnreadable;
    };
    if focus_root != expected_root {
        return KeyboardOwnerState::FocusOutsideElementWindow;
    }
    KeyboardOwnerState::Verified
}

/// Whether the verified target still owns the desktop's keyboard focus. The
/// element's host root is resolved through UIA before the native snapshot, so
/// no provider call can run after the ownership evidence was read.
pub(crate) fn is_verified(
    element: &UIAElement,
    target: &ProcessIdentity,
    deadline: Deadline,
) -> bool {
    imp::is_verified(element, target, deadline)
}

#[cfg(target_os = "windows")]
mod imp {
    use super::{KeyboardOwnerSnapshot, keyboard_owner_state};
    use crate::system::process_identity;
    use crate::system::window::frame_identity;
    use crate::system::window::window_enum::WindowHandle;
    use crate::tree::element::UIAElement;
    use agent_desktop_core::{Deadline, ProcessId, ProcessIdentity};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GUITHREADINFO, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId,
    };

    /// The focus and active windows one GUI thread reports.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) struct GuiFocus {
        pub(super) focus: Option<isize>,
        pub(super) active: Option<isize>,
    }

    /// The Win32 reads the owner snapshot is built from, so tests drive the
    /// production collector with a scripted desktop instead of hand-building
    /// its output.
    pub(super) trait Win32FocusReader {
        fn foreground_window(&mut self) -> Option<isize>;
        fn thread_and_process(&mut self, handle: isize) -> (Option<u32>, Option<u32>);
        fn hosted_application_pid(&mut self, handle: isize) -> Option<u32>;
        fn gui_thread_info(&mut self, thread: u32) -> Option<GuiFocus>;
        fn root_of_hwnd(&mut self, handle: isize) -> Option<isize>;
        fn instance_matches(&mut self, pid: u32, instance: &str) -> bool;
    }

    struct LiveWin32FocusReader;

    impl Win32FocusReader for LiveWin32FocusReader {
        fn foreground_window(&mut self) -> Option<isize> {
            let handle = unsafe { GetForegroundWindow() };
            (!handle.is_null()).then_some(handle as isize)
        }

        fn thread_and_process(&mut self, handle: isize) -> (Option<u32>, Option<u32>) {
            let mut process = 0;
            let thread = unsafe { GetWindowThreadProcessId(handle as WindowHandle, &mut process) };
            (
                (thread != 0).then_some(thread),
                (thread != 0 && process != 0).then_some(process),
            )
        }

        fn hosted_application_pid(&mut self, handle: isize) -> Option<u32> {
            frame_identity::hosted_application_pid(handle as WindowHandle).map(u32::from)
        }

        fn gui_thread_info(&mut self, thread: u32) -> Option<GuiFocus> {
            let mut info = GUITHREADINFO {
                cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            if unsafe { GetGUIThreadInfo(thread, &mut info) } == 0 {
                return None;
            }
            Some(GuiFocus {
                focus: (!info.hwndFocus.is_null()).then_some(info.hwndFocus as isize),
                active: (!info.hwndActive.is_null()).then_some(info.hwndActive as isize),
            })
        }

        fn root_of_hwnd(&mut self, handle: isize) -> Option<isize> {
            crate::tree::hit_test::corroborate::root_of_hwnd(handle)
        }

        fn instance_matches(&mut self, pid: u32, instance: &str) -> bool {
            process_identity::matches_instance(ProcessId::new(pid), instance).unwrap_or(false)
        }
    }

    pub(super) fn is_verified(
        element: &UIAElement,
        target: &ProcessIdentity,
        deadline: Deadline,
    ) -> bool {
        if deadline.is_expired() {
            return false;
        }
        let Some(expected_root) = element_root(element, deadline) else {
            return false;
        };
        let snapshot = collect_native_owner(&mut LiveWin32FocusReader, target);
        keyboard_owner_state(u32::from(target.pid), expected_root, &snapshot).is_verified()
    }

    pub(super) fn collect_native_owner(
        reader: &mut impl Win32FocusReader,
        target: &ProcessIdentity,
    ) -> KeyboardOwnerSnapshot {
        let foreground = reader.foreground_window();
        let (foreground_thread, native_process) = match foreground {
            Some(handle) => reader.thread_and_process(handle),
            None => (None, None),
        };
        let hosted_process = foreground.and_then(|handle| reader.hosted_application_pid(handle));
        let foreground_instance_matches =
            native_process.is_some_and(|pid| reader.instance_matches(pid, &target.instance));
        let hosted_instance_matches = hosted_process
            .filter(|&pid| pid == u32::from(target.pid))
            .is_some_and(|pid| reader.instance_matches(pid, &target.instance));
        let foreground_root = foreground.and_then(|handle| reader.root_of_hwnd(handle));
        let gui = foreground_thread.and_then(|thread| reader.gui_thread_info(thread));
        let focus_window = gui.and_then(|info| info.focus);
        let active_window = gui.and_then(|info| info.active);
        let focus_process = focus_window.and_then(|handle| reader.thread_and_process(handle).1);
        let focus_instance_matches =
            focus_process.is_some_and(|pid| reader.instance_matches(pid, &target.instance));
        let focus_root = focus_window.and_then(|handle| reader.root_of_hwnd(handle));
        let active_root_matches_foreground = match (active_window, foreground_root) {
            (None, _) => true,
            (Some(active), Some(root)) => reader.root_of_hwnd(active) == Some(root),
            (Some(_), None) => false,
        };
        let foreground_after = reader.foreground_window();
        KeyboardOwnerSnapshot {
            foreground_before: foreground,
            foreground_after,
            foreground_thread,
            foreground_process: native_process,
            hosted_process,
            foreground_root,
            foreground_instance_matches,
            hosted_instance_matches,
            focus_window,
            focus_process,
            focus_root,
            focus_instance_matches,
            active_root_matches_foreground,
        }
    }

    fn element_root(element: &UIAElement, deadline: Deadline) -> Option<isize> {
        let client = crate::tree::automation::automation_client().ok()?;
        let walker = client.get_raw_view_walker().ok()?;
        crate::tree::hit_test::corroborate::element_root_hwnd(element, &walker, deadline)
            .ok()
            .flatten()
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use crate::tree::element::UIAElement;
    use agent_desktop_core::{Deadline, ProcessIdentity};

    pub(super) fn is_verified(
        _element: &UIAElement,
        _target: &ProcessIdentity,
        _deadline: Deadline,
    ) -> bool {
        false
    }
}

#[cfg(all(test, target_os = "windows"))]
#[path = "keyboard_owner_tests.rs"]
mod tests;
