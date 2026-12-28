//! The `App Paths` registry key, which the Run dialog and `ShellExecute` read
//! to find applications installed outside the system directories, such as
//! `chrome.exe` or `msedge.exe`.

use std::path::PathBuf;

const APP_PATHS_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\App Paths";

/// Reads both string types and lets the API expand `%ProgramFiles%` and other
/// environment references, which `REG_EXPAND_SZ` values rely on.
#[cfg(target_os = "windows")]
const APP_PATH_VALUE_FLAGS: u32 = windows_sys::Win32::System::Registry::RRF_RT_REG_SZ
    | windows_sys::Win32::System::Registry::RRF_RT_REG_EXPAND_SZ;

/// The executable registered for `image` under the current user's, then the
/// machine's, `App Paths` key, when it names an existing file.
#[cfg(target_os = "windows")]
pub(crate) fn registered_app_path(image: &str) -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    let subkey = format!(r"{APP_PATHS_KEY}\{image}");
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .filter_map(|root| read_default_value(root, &subkey))
        .filter_map(|value| parse_registered_path(&value))
        .find(|path| path.is_file())
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn registered_app_path(_image: &str) -> Option<PathBuf> {
    None
}

/// An `App Paths` default value names an absolute executable, sometimes
/// wrapped in quotes.
pub(crate) fn parse_registered_path(value: &str) -> Option<PathBuf> {
    let unquoted = value.trim().trim_matches('"').trim();
    let path = PathBuf::from(unquoted);
    path.is_absolute().then_some(path)
}

#[cfg(target_os = "windows")]
fn read_default_value(
    root: windows_sys::Win32::System::Registry::HKEY,
    subkey: &str,
) -> Option<String> {
    use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::RegGetValueW;

    const MAX_ATTEMPTS: usize = 3;

    let key: Vec<u16> = subkey.encode_utf16().chain(Some(0)).collect();
    for _ in 0..MAX_ATTEMPTS {
        let mut size: u32 = 0;
        let status = unsafe {
            RegGetValueW(
                root,
                key.as_ptr(),
                std::ptr::null(),
                APP_PATH_VALUE_FLAGS,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut size,
            )
        };
        if status != ERROR_SUCCESS || size == 0 {
            return None;
        }
        let mut buffer = vec![0u16; (size as usize).div_ceil(2)];
        let mut bytes = (buffer.len() * std::mem::size_of::<u16>()) as u32;
        let status = unsafe {
            RegGetValueW(
                root,
                key.as_ptr(),
                std::ptr::null(),
                APP_PATH_VALUE_FLAGS,
                std::ptr::null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if status == ERROR_MORE_DATA {
            continue;
        }
        if status != ERROR_SUCCESS {
            return None;
        }
        return Some(decode_registry_string(&buffer, bytes));
    }
    None
}

#[cfg(target_os = "windows")]
fn decode_registry_string(buffer: &[u16], bytes_written: u32) -> String {
    let units = (bytes_written as usize / std::mem::size_of::<u16>()).min(buffer.len());
    let written = &buffer[..units];
    let length = written
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(written.len());
    String::from_utf16_lossy(&written[..length])
}

#[cfg(test)]
#[path = "launch_app_paths_tests.rs"]
mod tests;
