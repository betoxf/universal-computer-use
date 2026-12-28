//! Launching a packaged (Store or MSIX) application by its application user
//! model id, which has no executable path to start.

#[cfg(target_os = "windows")]
use core::ffi::c_void;

use agent_desktop_core::{
    AdapterError, Deadline, ErrorCode, InteractionLease, LaunchArrival, ProcessId,
    system::launch_options::LaunchOptions, system::launch_result::LaunchResult,
};

use super::super::process_identity::ProcessIdentity;
use super::super::process_table::{ProcessRow, process_snapshot};
use super::launch_attach::{Start, start_decision};
use super::launch_watch::{Sighting, Target, observe_window, windowed_pids};
use super::{after_launch, before_launch, spawned_result};

#[cfg(target_os = "windows")]
use windows::core::{GUID, HRESULT, IUnknown, Interface, PCWSTR};

const APPS_FOLDER_PREFIX: &str = "shell:appsfolder\\";
const MAX_APP_ID_LENGTH: usize = 256;

/// How a launch target starts: as a packaged application through the
/// activation manager, as a shell `AppsFolder` entry that is not a packaged
/// application, or as a path the process launch handles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LaunchTarget<'a> {
    Packaged(&'a str),
    ShellEntry,
    Path,
}

/// Decides which launch path a target takes.
///
/// Only `<package family>!<application>` names a packaged application, bare or
/// behind `shell:AppsFolder\`. The activation manager starts exactly that shape
/// and answers `E_INVALIDARG` for every other shell entry, so a classic
/// `shell:AppsFolder\{<guid>}\<exe>` entry is reported as one here instead of
/// being sent to activation.
pub(super) fn launch_target(target: &str) -> LaunchTarget<'_> {
    let shell_form = target.to_ascii_lowercase().starts_with(APPS_FOLDER_PREFIX);
    let id = if shell_form {
        &target[APPS_FOLDER_PREFIX.len()..]
    } else {
        target
    };
    if !is_sound_application_id(id) {
        return LaunchTarget::Path;
    }
    if has_application_id_shape(id) {
        return LaunchTarget::Packaged(id);
    }
    if shell_form {
        return LaunchTarget::ShellEntry;
    }
    LaunchTarget::Path
}

/// The refusal a shell `AppsFolder` entry that names no packaged application
/// gets. Activation only starts packaged applications, and this tool carries no
/// shell verb to start a classic entry with, so the launch refuses before
/// dispatch rather than sending activation an id it rejects.
pub(super) fn shell_entry_refusal(id: &str) -> AdapterError {
    AdapterError::new(
        ErrorCode::InvalidArgs,
        "This shell:AppsFolder entry is not a packaged application id, and a classic entry cannot be launched from its AppsFolder id",
    )
    .with_details(serde_json::json!({ "app_name": id }))
    .with_suggestion(
        "Pass the packaged app id from Get-StartApps (`<package family>!<application>`), or the classic entry's executable path or bare image name.",
    )
}

fn is_sound_application_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_APP_ID_LENGTH
        && !id.contains("..")
        && !id.contains('/')
        && !id.chars().any(char::is_control)
}

fn has_application_id_shape(id: &str) -> bool {
    let Some((family, application)) = id.split_once('!') else {
        return false;
    };
    let plain = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    };
    plain(family) && family.contains('_') && plain(application) && !application.contains('!')
}

pub(super) fn launch_packaged(
    id: &str,
    options: &LaunchOptions,
    deadline: Deadline,
    lease: InteractionLease,
) -> Result<LaunchResult, AdapterError> {
    deadline.ensure_remaining().map_err(before_launch)?;
    let begun_ms = unix_now_ms();
    let arguments = activation_arguments(options).map_err(before_launch)?;
    let start = start_decision(id, options, running_pids, || windowed_pids(deadline))
        .map_err(before_launch)?;
    let pid = match start {
        Start::Attach(pid) => pid,
        Start::Activate => activate(id, arguments.as_deref()).map_err(before_launch)?,
    };
    let Observed {
        token,
        started_ms,
        sighting,
    } = observe_instance(pid, options, deadline)?;
    drop(lease);
    if matches!(start, Start::Attach(_)) {
        let window = sighting.seen.map(|seen| seen.window);
        return Ok(super::launch_result(super::Reported {
            id,
            pid,
            process_instance: token,
            window,
            arrival: LaunchArrival::Attached,
            suggestion: None,
        }));
    }
    let mut result = spawned_result(id, pid, token, sighting);
    if started_ms < begun_ms && result.window.is_some() {
        result.disposition = LaunchArrival::Forwarded.facts().disposition();
    }
    Ok(result)
}

struct Observed {
    token: String,
    started_ms: u64,
    sighting: Sighting,
}

/// Reads the exact instance token of the process the launch acts on and
/// watches for the window it owns.
fn observe_instance(
    pid: ProcessId,
    options: &LaunchOptions,
    deadline: Deadline,
) -> Result<Observed, AdapterError> {
    let identity = ProcessIdentity::capture(pid)
        .map_err(after_launch)?
        .ok_or_else(|| {
            after_launch(
                AdapterError::new(
                    ErrorCode::AppUnresponsive,
                    "The launch target has no exact process instance token",
                )
                .with_details(serde_json::json!({ "pid": pid, "complete": false })),
            )
        })?;
    let token = identity.token();
    let target = Target {
        pid,
        process_instance: &token,
        started_ms: identity.started_unix_ms(),
        resident: None,
    };
    let sighting = observe_window(&target, options, deadline)?;
    Ok(Observed {
        token,
        started_ms: identity.started_unix_ms(),
        sighting,
    })
}

/// The argument string a packaged activation carries, or `INVALID_ARGS` for
/// an option activation cannot honor: it has no environment and no working
/// directory to set, and dropping them silently would run a different launch.
fn activation_arguments(options: &LaunchOptions) -> Result<Option<String>, AdapterError> {
    if !options.env.is_empty() || options.cwd.is_some() {
        return Err(AdapterError::new(
            ErrorCode::InvalidArgs,
            "A packaged application launch takes no --env or --cwd",
        ));
    }
    if options.args.is_empty() {
        return Ok(None);
    }
    let quoted: Vec<String> = options
        .args
        .iter()
        .map(|arg| super::quote_arg(arg))
        .collect();
    Ok(Some(quoted.join(" ")))
}

/// The pids whose application user model id is `id`, from a complete table
/// read.
///
/// The read is part of the result: a launch has to see the instances it
/// refuses, or the one it attaches to, so a table that cannot be read is an
/// error instead of an empty answer that activates anyway.
fn running_pids(id: &str) -> Result<Vec<ProcessId>, AdapterError> {
    running_pids_with(id, process_snapshot)
}

fn running_pids_with(
    id: &str,
    snapshot: fn() -> Result<Vec<ProcessRow>, AdapterError>,
) -> Result<Vec<ProcessId>, AdapterError> {
    Ok(snapshot()?
        .into_iter()
        .filter(|row| holds_application_id(row, id))
        .map(|row| row.pid)
        .collect())
}

#[cfg(target_os = "windows")]
fn holds_application_id(row: &ProcessRow, id: &str) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, u32::from(row.pid)) };
    if handle.is_null() {
        return false;
    }
    let mut length = 0u32;
    unsafe { GetApplicationUserModelId(handle, &mut length, std::ptr::null_mut()) };
    let mut buffer = vec![0u16; length as usize];
    let status = unsafe { GetApplicationUserModelId(handle, &mut length, buffer.as_mut_ptr()) };
    unsafe { CloseHandle(handle) };
    status == 0
        && super::super::process_identity::wide_buffer_to_string(&buffer).eq_ignore_ascii_case(id)
}

#[cfg(not(target_os = "windows"))]
fn holds_application_id(_row: &ProcessRow, _id: &str) -> bool {
    false
}

fn unix_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

/// The `IApplicationActivationManager` vtable slots this file calls, in
/// declaration order: the three `IUnknown` slots, then `ActivateApplication`.
#[cfg(target_os = "windows")]
#[repr(C)]
struct ActivationManagerVtable {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    _add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    activate_application:
        unsafe extern "system" fn(*mut c_void, PCWSTR, PCWSTR, i32, *mut u32) -> HRESULT,
}

#[cfg(target_os = "windows")]
unsafe fn activation_vtable(instance: *mut c_void) -> *const ActivationManagerVtable {
    unsafe { *(instance as *const *const ActivationManagerVtable) }
}

/// Activates the packaged application and returns the pid it started.
///
/// The activation manager has no flag that starts a packaged application
/// without raising it, so this always takes the foreground. It is reached only
/// when the launch asked for activation, carries arguments, or found no
/// windowed instance to attach to. A launch that did not ask to activate runs
/// under the front guard, which puts the user's window back.
#[cfg(target_os = "windows")]
fn activate(id: &str, arguments: Option<&str>) -> Result<ProcessId, AdapterError> {
    use windows::Win32::System::Com::{
        CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    };

    const ACTIVATION_MANAGER_CLSID: GUID = GUID::from_u128(0x45ba127d_10a8_46ea_8ab7_56ea9078943c);
    const ACTIVATION_MANAGER_IID: GUID = GUID::from_u128(0x2e941141_7f97_4756_ba1d_9decde894a3d);
    const AO_NOERRORUI: i32 = 0x2;

    let wide: Vec<u16> = id.encode_utf16().chain(Some(0)).collect();
    let argument_wide: Option<Vec<u16>> =
        arguments.map(|text| text.encode_utf16().chain(Some(0)).collect());
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let creation: IUnknown =
            CoCreateInstance(&ACTIVATION_MANAGER_CLSID, None, CLSCTX_LOCAL_SERVER)
                .map_err(|error| activation_error(id, error.code().0))?;
        let mut manager: *mut c_void = std::ptr::null_mut();
        ((*activation_vtable(creation.as_raw())).query_interface)(
            creation.as_raw(),
            &ACTIVATION_MANAGER_IID,
            &mut manager,
        )
        .ok()
        .map_err(|error| activation_error(id, error.code().0))?;
        if manager.is_null() {
            const E_POINTER: i32 = 0x8000_4003_u32 as i32;
            return Err(activation_error(id, E_POINTER));
        }
        let mut pid = 0u32;
        let activated = ((*activation_vtable(manager)).activate_application)(
            manager,
            PCWSTR(wide.as_ptr()),
            argument_wide
                .as_ref()
                .map_or(PCWSTR::null(), |wide| PCWSTR(wide.as_ptr())),
            AO_NOERRORUI,
            &mut pid,
        );
        let _ = ((*activation_vtable(manager)).release)(manager);
        activated
            .ok()
            .map_err(|error| activation_error(id, error.code().0))?;
        Ok(ProcessId::from(pid))
    }
}

#[cfg(not(target_os = "windows"))]
fn activate(_id: &str, _arguments: Option<&str>) -> Result<ProcessId, AdapterError> {
    Err(AdapterError::not_supported("launch_app"))
}

/// The HRESULT a Win32 error code carries, as the `HRESULT_FROM_WIN32` macro in
/// `winerror.h` builds it: facility 7 with the low word of the code.
#[cfg(target_os = "windows")]
const fn hresult_from_win32(code: u32) -> i32 {
    if code <= 0xFFFF {
        ((code & 0x0000_FFFF) | (7 << 16) | 0x8000_0000) as i32
    } else {
        code as i32
    }
}

#[cfg(target_os = "windows")]
fn activation_error(id: &str, hresult: i32) -> AdapterError {
    use windows_sys::Win32::Foundation::{
        E_APPLICATION_NOT_REGISTERED, E_MONITOR_RESOLUTION_TOO_LOW, ERROR_INSTALL_PACKAGE_NOT_FOUND,
    };

    const E_INSTALL_PACKAGE_NOT_FOUND: i32 = hresult_from_win32(ERROR_INSTALL_PACKAGE_NOT_FOUND);
    let detail = super::super::runtime::hresult::com_hresult_detail(hresult);
    let mut error = match hresult {
        E_INSTALL_PACKAGE_NOT_FOUND | E_APPLICATION_NOT_REGISTERED => AdapterError::new(
            ErrorCode::AppNotFound,
            "No installed packaged application has this application user model id",
        )
        .with_platform_detail(detail)
        .with_suggestion(
            "Pass an id from Get-StartApps (`<package family>!<application>`), optionally as `shell:AppsFolder\\<id>`.",
        ),
        E_MONITOR_RESOLUTION_TOO_LOW => AdapterError::new(
            ErrorCode::ActionFailed,
            "The display resolution is too low to activate this packaged application",
        )
        .with_platform_detail(detail)
        .with_suggestion(
            "Raise the display resolution or the display scale, then launch the application again.",
        ),
        _ => super::super::runtime::hresult::hresult_error(
            "ApplicationActivationManager",
            hresult,
            "activate the packaged application",
        ),
    };
    error = error.with_details(serde_json::json!({ "app_name": id }));
    error
}

#[cfg(test)]
#[path = "launch_packaged_tests.rs"]
mod tests;
