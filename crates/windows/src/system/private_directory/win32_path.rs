//! The Win32 form of a private path, in both directions.
//!
//! Rust's own file opens hand the kernel an absolute path in the `\\?\`
//! verbatim form, which is what lets a name longer than `MAX_PATH` reach the
//! kernel at all; a direct `CreateDirectoryW` or `CreateFileW` call loses
//! that. [`verbatim_path`] restores it, and [`final_name`] reads the same form
//! back from a handle, which is how
//! [`validate_final_path`](super::validate_final_path) proves a name resolved
//! to the object it was meant to name.
//!
//! Win32 resolves separators and dot segments only *before* the prefix: a
//! verbatim name turns that normalization off, so prefixing first would make
//! `C:\state\.\leaf` a literal and invalid name. `GetFullPathNameW` therefore
//! does the resolution — `.`, `..`, `/` and relative segments all included —
//! and only the resolved absolute path is prefixed. A path already in
//! verbatim or device form is returned as written, never prefixed twice.

use std::fs::File;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{ERROR_FILENAME_EXCED_RANGE, HANDLE};
use windows_sys::Win32::Storage::FileSystem::{GetFinalPathNameByHandleW, GetFullPathNameW};

const SEP: u16 = b'\\' as u16;
const COLON: u16 = b':' as u16;
const MAX_PATH: usize = 260;
const VERBATIM_PREFIX: [u16; 4] = [SEP, SEP, b'?' as u16, SEP];
const DEVICE_PREFIX: [u16; 4] = [SEP, SEP, b'.' as u16, SEP];
const VERBATIM_UNC_PREFIX: [u16; 8] = [
    SEP,
    SEP,
    b'?' as u16,
    SEP,
    b'U' as u16,
    b'N' as u16,
    b'C' as u16,
    SEP,
];

/// `path` in the form the kernel accepts for a name of any length: the Win32
/// resolution of its separators and dot segments, then the `\\?\` (or
/// `\\?\UNC\`) prefix Rust's own opens apply.
pub(crate) fn verbatim_path(path: &Path) -> std::io::Result<PathBuf> {
    let wide = kernel_name(path)?;
    Ok(PathBuf::from(std::ffi::OsString::from_wide(&wide)))
}

/// [`verbatim_path`] as a NUL-terminated wide string, refusing an interior NUL
/// that would silently truncate the name.
pub(crate) fn wide_null(path: &Path) -> std::io::Result<Vec<u16>> {
    let mut wide = kernel_name(path)?;
    wide.push(0);
    Ok(wide)
}

pub(super) fn kernel_name(path: &Path) -> std::io::Result<Vec<u16>> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if wide.contains(&0) {
        return Err(super::invalid_input(
            "a private path contains an interior NUL",
        ));
    }
    if wide.starts_with(&VERBATIM_PREFIX) || wide.starts_with(&DEVICE_PREFIX) {
        return Ok(wide);
    }
    match resolved(&wide) {
        Ok(full) => Ok(prefixed(full)),
        Err(error)
            if error.raw_os_error() == Some(ERROR_FILENAME_EXCED_RANGE as i32)
                && is_absolute(&wide) =>
        {
            Ok(prefixed(wide))
        }
        Err(error) => Err(error),
    }
}

/// `GetFullPathNameW` resolves the name against the working directory, which
/// also folds every `.`, `..` and `/` segment Win32 would have applied. Its
/// own input is capped at `MAX_PATH`; a longer absolute name is answered by
/// [`kernel_name`] from the caller's own text instead.
fn resolved(wide: &[u16]) -> std::io::Result<Vec<u16>> {
    let mut input = Vec::with_capacity(wide.len() + 1);
    input.extend_from_slice(wide);
    input.push(0);
    let mut buffer = vec![0_u16; input.len().max(MAX_PATH)];
    loop {
        let written = unsafe {
            GetFullPathNameW(
                input.as_ptr(),
                buffer.len() as u32,
                buffer.as_mut_ptr(),
                std::ptr::null_mut(),
            )
        };
        if written == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if written as usize >= buffer.len() {
            buffer = vec![0_u16; written as usize];
            continue;
        }
        buffer.truncate(written as usize);
        return Ok(buffer);
    }
}

fn prefixed(full: Vec<u16>) -> Vec<u16> {
    let mut prefixed = Vec::with_capacity(full.len() + VERBATIM_UNC_PREFIX.len());
    if full.starts_with(&[SEP, SEP]) {
        prefixed.extend_from_slice(&VERBATIM_UNC_PREFIX);
        prefixed.extend_from_slice(&full[2..]);
    } else {
        prefixed.extend_from_slice(&VERBATIM_PREFIX);
        prefixed.extend_from_slice(&full);
    }
    prefixed
}

/// The handle's own name, in the same `\\?\` form [`verbatim_path`] produces.
pub(super) fn final_name(handle: &File) -> std::io::Result<Vec<u16>> {
    let raw: HANDLE = handle.as_raw_handle() as HANDLE;
    let mut buffer = vec![0_u16; MAX_PATH];
    loop {
        let written =
            unsafe { GetFinalPathNameByHandleW(raw, buffer.as_mut_ptr(), buffer.len() as u32, 0) };
        if written == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if written as usize >= buffer.len() {
            buffer = vec![0_u16; written as usize + 1];
            continue;
        }
        buffer.truncate(written as usize);
        return Ok(buffer);
    }
}

/// Whether `wide` names an absolute path: a drive letter followed by `:\`, or
/// a `\\server\share` root.
fn is_absolute(wide: &[u16]) -> bool {
    match wide {
        [drive, COLON, SEP, ..] => {
            u8::try_from(*drive).is_ok_and(|byte| byte.is_ascii_alphabetic())
        }
        [SEP, SEP, ..] => true,
        _ => false,
    }
}
