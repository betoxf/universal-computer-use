//! The MTA-usage native the COM bootstrap registers with, and the HRESULT rule
//! that decides whether a registration succeeded.

pub(crate) fn classify_mta_usage_hresult(hresult: i32) -> Result<(), i32> {
    if hresult >= 0 { Ok(()) } else { Err(hresult) }
}

#[cfg(target_os = "windows")]
pub(crate) fn co_increment_mta_usage() -> (i32, usize) {
    use windows_sys::Win32::System::Com::{CO_MTA_USAGE_COOKIE, CoIncrementMTAUsage};
    let mut cookie: CO_MTA_USAGE_COOKIE = std::ptr::null_mut();
    let hresult = unsafe { CoIncrementMTAUsage(&mut cookie) };
    (hresult, cookie.expose_provenance())
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn co_increment_mta_usage() -> (i32, usize) {
    (crate::system::runtime::hresult::S_OK, 0)
}

#[cfg(test)]
#[path = "mta_usage_tests.rs"]
mod tests;
