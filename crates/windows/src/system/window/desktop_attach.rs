//! Window enumeration from a thread that does not start on the interactive
//! desktop, and the diagnosis when it still sees nothing it can enumerate.

use agent_desktop_core::AdapterError;

/// Where one enumeration call stands. `first_error` is the Win32 code the
/// first failed sweep left behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EnumPhase {
    Own,
    Attaching { first_error: u32 },
    Default { first_error: u32 },
    Done,
    Failed(EnumFailure),
}

/// The codes a failed enumeration reports: the first sweep, the refused
/// attach to the Default desktop, and the sweep after the attach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EnumFailure {
    pub(crate) first_error: u32,
    pub(crate) attach_error: Option<u32>,
    pub(crate) retry_error: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EnumEvent {
    Swept,
    SweepFailed(u32),
    Attached,
    AttachRefused(u32),
}

impl EnumPhase {
    pub(crate) fn advance(self, event: EnumEvent) -> Self {
        match (self, event) {
            (Self::Own, EnumEvent::Swept) => Self::Done,
            (Self::Own, EnumEvent::SweepFailed(first_error)) => Self::Attaching { first_error },
            (Self::Attaching { first_error }, EnumEvent::Attached) => Self::Default { first_error },
            (Self::Attaching { first_error }, EnumEvent::AttachRefused(code)) => {
                Self::Failed(EnumFailure {
                    first_error,
                    attach_error: Some(code),
                    retry_error: None,
                })
            }
            (Self::Default { .. }, EnumEvent::Swept) => Self::Done,
            (Self::Default { first_error }, EnumEvent::SweepFailed(code)) => {
                Self::Failed(EnumFailure {
                    first_error,
                    attach_error: None,
                    retry_error: Some(code),
                })
            }
            (unchanged, _) => unchanged,
        }
    }
}

/// Runs the enumeration once on the calling desktop and, when that sweep
/// fails, once more after attaching the thread to the `Default` desktop.
///
/// Every `EnumWindows` pass in the crate runs through this, so a failed sweep
/// is never read as an empty desktop. A sweep that fails both times, or an
/// attach the platform refuses, returns the codes of each attempt.
pub(crate) fn drive_enumeration(
    mut sweep: impl FnMut() -> EnumEvent,
    mut attach: impl FnMut() -> Result<(), u32>,
) -> Result<(), EnumFailure> {
    let mut phase = EnumPhase::Own;
    loop {
        phase = match phase {
            EnumPhase::Own | EnumPhase::Default { .. } => phase.advance(sweep()),
            EnumPhase::Attaching { .. } => phase.advance(match attach() {
                Ok(()) => EnumEvent::Attached,
                Err(code) => EnumEvent::AttachRefused(code),
            }),
            EnumPhase::Done => return Ok(()),
            EnumPhase::Failed(failure) => return Err(failure),
        };
    }
}

/// The window station, desktop and session a failed enumeration ran on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DesktopContext {
    pub(crate) station: Option<String>,
    pub(crate) desktop: Option<String>,
    pub(crate) session: Option<u32>,
}

impl DesktopContext {
    fn is_interactive(&self) -> bool {
        let named = |value: &Option<String>, expected: &str| {
            value
                .as_deref()
                .is_some_and(|name| name.eq_ignore_ascii_case(expected))
        };
        named(&self.station, "WinSta0") && named(&self.desktop, "Default")
    }
}

pub(crate) fn enumeration_failure(failure: EnumFailure, context: &DesktopContext) -> AdapterError {
    let shown = |value: &Option<String>| value.clone().unwrap_or_else(|| "unknown".to_string());
    let last = failure.retry_error.unwrap_or(failure.first_error);
    let mut detail = format!(
        "Win32 error: {last}; station: {}; desktop: {}; session: {}",
        shown(&context.station),
        shown(&context.desktop),
        context
            .session
            .map_or_else(|| "unknown".to_string(), |session| session.to_string())
    );
    if let Some(code) = failure.attach_error {
        detail.push_str(&format!(
            "; attach to Default desktop refused: Win32 error {code}"
        ));
    }
    let mut error = AdapterError::internal("EnumWindows failed to enumerate top-level windows")
        .with_platform_detail(detail)
        .with_details(serde_json::json!({
            "win32_error": last,
            "first_win32_error": failure.first_error,
            "desktop_attach_error": failure.attach_error,
            "window_station": context.station,
            "desktop": context.desktop,
            "session_id": context.session,
        }));
    if !context.is_interactive() {
        error = error.with_suggestion(
            "Run agent-desktop in the interactive user session (WinSta0\\Default). A sandbox, a service or an ssh login runs on another window station or desktop, which holds no application windows.",
        );
    }
    error
}

#[cfg(target_os = "windows")]
thread_local! {
    static ATTACHED_DEFAULT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Attaches the calling thread to the `Default` desktop of its window
/// station. The desktop handle stays open for the life of the thread, because
/// a desktop in use cannot be closed. Returns the Win32 error on refusal.
#[cfg(target_os = "windows")]
pub(crate) fn attach_default_desktop() -> Result<(), u32> {
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::System::StationsAndDesktops::{
        DESKTOP_ENUMERATE, DESKTOP_READOBJECTS, DESKTOP_SWITCHDESKTOP, OpenDesktopW,
        SetThreadDesktop,
    };

    if ATTACHED_DEFAULT.with(std::cell::Cell::get) {
        return Ok(());
    }
    let name: Vec<u16> = "Default".encode_utf16().chain(Some(0)).collect();
    let desktop = unsafe {
        OpenDesktopW(
            name.as_ptr(),
            0,
            0,
            DESKTOP_READOBJECTS | DESKTOP_ENUMERATE | DESKTOP_SWITCHDESKTOP,
        )
    };
    if desktop.is_null() {
        return Err(unsafe { GetLastError() });
    }
    if unsafe { SetThreadDesktop(desktop) } == 0 {
        let code = unsafe { GetLastError() };
        unsafe { windows_sys::Win32::System::StationsAndDesktops::CloseDesktop(desktop) };
        return Err(code);
    }
    ATTACHED_DEFAULT.with(|attached| attached.set(true));
    Ok(())
}

#[cfg(target_os = "windows")]
pub(crate) fn current_context() -> DesktopContext {
    use windows_sys::Win32::System::StationsAndDesktops::{
        GetProcessWindowStation, GetThreadDesktop,
    };
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;

    let (station, desktop) = unsafe {
        (
            user_object_name(GetProcessWindowStation()),
            user_object_name(GetThreadDesktop(GetCurrentThreadId())),
        )
    };
    DesktopContext {
        station,
        desktop,
        session: current_session(),
    }
}

#[cfg(target_os = "windows")]
fn current_session() -> Option<u32> {
    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;

    let mut session = 0u32;
    let known = unsafe { ProcessIdToSessionId(std::process::id(), &mut session) } != 0;
    known.then_some(session)
}

#[cfg(target_os = "windows")]
unsafe fn user_object_name(handle: windows_sys::Win32::Foundation::HANDLE) -> Option<String> {
    use windows_sys::Win32::System::StationsAndDesktops::{GetUserObjectInformationW, UOI_NAME};

    if handle.is_null() {
        return None;
    }
    let mut needed = 0u32;
    unsafe { GetUserObjectInformationW(handle, UOI_NAME, std::ptr::null_mut(), 0, &mut needed) };
    if needed == 0 {
        return None;
    }
    let mut buffer = vec![0u16; (needed as usize).div_ceil(2)];
    let read = unsafe {
        GetUserObjectInformationW(
            handle,
            UOI_NAME,
            buffer.as_mut_ptr().cast(),
            needed,
            &mut needed,
        )
    };
    if read == 0 {
        return None;
    }
    Some(crate::system::process_identity::wide_buffer_to_string(
        &buffer,
    ))
}

#[cfg(test)]
#[path = "desktop_attach_tests.rs"]
mod tests;

#[cfg(all(test, target_os = "windows"))]
#[path = "desktop_attach_live_tests.rs"]
mod live_tests;
