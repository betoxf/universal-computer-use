use super::*;

#[test]
fn a_plain_absolute_value_is_the_executable() {
    assert_eq!(
        parse_registered_path(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
        Some(PathBuf::from(
            r"C:\Program Files\Google\Chrome\Application\chrome.exe"
        ))
    );
}

#[test]
fn quotes_and_surrounding_whitespace_are_stripped() {
    assert_eq!(
        parse_registered_path("  \"C:\\Tools\\app.exe\"  "),
        Some(PathBuf::from(r"C:\Tools\app.exe"))
    );
}

#[test]
fn relative_and_empty_values_are_rejected() {
    for value in ["", "   ", "\"\"", "app.exe", r"Tools\app.exe", r"C:app.exe"] {
        assert_eq!(parse_registered_path(value), None, "{value:?}");
    }
}

#[test]
fn an_unregistered_image_resolves_to_nothing() {
    let image = format!("agent-desktop-unregistered-{}.exe", std::process::id());
    assert_eq!(registered_app_path(&image), None);
}

#[cfg(target_os = "windows")]
#[test]
fn app_path_reads_accept_both_string_types_and_expand_them() {
    use windows_sys::Win32::System::Registry::{RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ};

    assert_eq!(APP_PATH_VALUE_FLAGS & RRF_RT_REG_SZ, RRF_RT_REG_SZ);
    assert_eq!(
        APP_PATH_VALUE_FLAGS & RRF_RT_REG_EXPAND_SZ,
        RRF_RT_REG_EXPAND_SZ
    );
    assert_eq!(APP_PATH_VALUE_FLAGS & RRF_NOEXPAND, 0);
}

#[cfg(target_os = "windows")]
#[test]
fn decoded_values_stop_at_the_terminating_nul() {
    let buffer = ['C' as u16, ':' as u16, 0, 'x' as u16];
    assert_eq!(decode_registry_string(&buffer, 8), "C:");
    assert_eq!(decode_registry_string(&buffer, 4), "C:");
}

#[cfg(target_os = "windows")]
struct TemporaryAppPath {
    image: String,
}

#[cfg(target_os = "windows")]
impl TemporaryAppPath {
    fn create(value: &str) -> Option<Self> {
        use windows_sys::Win32::Foundation::ERROR_SUCCESS;
        use windows_sys::Win32::System::Registry::{
            HKEY_CURRENT_USER, KEY_SET_VALUE, REG_EXPAND_SZ, RegCloseKey, RegCreateKeyExW,
            RegSetValueExW,
        };

        let image = format!("agent-desktop-expand-{}.exe", std::process::id());
        let key_name: Vec<u16> = format!(r"{APP_PATHS_KEY}\{image}")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut key = std::ptr::null_mut();
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                key_name.as_ptr(),
                0,
                std::ptr::null(),
                0,
                KEY_SET_VALUE,
                std::ptr::null(),
                &mut key,
                std::ptr::null_mut(),
            )
        };
        if status != ERROR_SUCCESS {
            return None;
        }
        let entry = Self { image };
        let data: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
        let status = unsafe {
            RegSetValueExW(
                key,
                std::ptr::null(),
                0,
                REG_EXPAND_SZ,
                data.as_ptr().cast(),
                (data.len() * std::mem::size_of::<u16>()) as u32,
            )
        };
        unsafe { RegCloseKey(key) };
        (status == ERROR_SUCCESS).then_some(entry)
    }
}

#[cfg(target_os = "windows")]
impl Drop for TemporaryAppPath {
    fn drop(&mut self) {
        use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteTreeW};

        let key_name: Vec<u16> = format!(r"{APP_PATHS_KEY}\{}", self.image)
            .encode_utf16()
            .chain(Some(0))
            .collect();
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key_name.as_ptr()) };
    }
}

#[cfg(target_os = "windows")]
#[test]
fn an_expand_sz_value_resolves_with_environment_expansion() {
    let Some(system_root) = std::env::var_os("SystemRoot") else {
        return;
    };
    let expected = PathBuf::from(system_root).join(r"System32\cmd.exe");
    if !expected.is_file() {
        return;
    }
    let Some(entry) = TemporaryAppPath::create(r#""%SystemRoot%\System32\cmd.exe""#) else {
        return;
    };
    assert_eq!(registered_app_path(&entry.image), Some(expected));
}

#[cfg(target_os = "windows")]
#[test]
fn a_registered_image_resolves_to_an_existing_file() {
    let Some(path) = ["chrome.exe", "msedge.exe", "wordpad.exe", "iexplore.exe"]
        .into_iter()
        .find_map(registered_app_path)
    else {
        return;
    };
    assert!(path.is_absolute(), "{path:?}");
    assert!(path.is_file(), "{path:?}");
}
