//! Extended-ACL inspection for helper paths, directories and open descriptors.

use std::ffi::{CString, c_int, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

pub(super) type Acl = *mut c_void;
type AclEntry = *mut c_void;
type AclPermset = *mut c_void;

pub(super) const ACL_TYPE_EXTENDED: c_int = 0x100;
const ACL_FIRST_ENTRY: c_int = 0;
const ACL_NEXT_ENTRY: c_int = -1;
const ACL_EXTENDED_ALLOW: c_int = 1;
const ACL_WRITE_DATA: c_int = 1 << 2;
const ACL_DELETE: c_int = 1 << 4;
const ACL_APPEND_DATA: c_int = 1 << 5;
const ACL_DELETE_CHILD: c_int = 1 << 6;
const ACL_WRITE_ATTRIBUTES: c_int = 1 << 8;
const ACL_WRITE_EXTATTRIBUTES: c_int = 1 << 10;
const ACL_WRITE_SECURITY: c_int = 1 << 12;
const ACL_CHANGE_OWNER: c_int = 1 << 13;

#[link(name = "System")]
unsafe extern "C" {
    fn acl_get_file(path: *const std::ffi::c_char, kind: c_int) -> Acl;
    fn acl_get_fd_np(fd: c_int, kind: c_int) -> Acl;
    fn acl_get_entry(acl: Acl, entry_id: c_int, entry: *mut AclEntry) -> c_int;
    fn acl_get_tag_type(entry: AclEntry, tag: *mut c_int) -> c_int;
    fn acl_get_permset(entry: AclEntry, permset: *mut AclPermset) -> c_int;
    fn acl_get_perm_np(permset: AclPermset, perm: c_int) -> c_int;
    fn acl_get_qualifier(entry: AclEntry) -> *mut c_void;
    fn mbr_uid_to_uuid(uid: u32, uuid: *mut u8) -> c_int;
    pub(super) fn acl_free(object: *mut c_void) -> c_int;
}

/// True when a path grants another principal a permission that changes what it
/// contains or how its entries are replaced.
pub(super) fn acl_has_mutating_allow(path: &Path) -> std::io::Result<bool> {
    let Some(acl) = acl_from_path(path)? else {
        return Ok(false);
    };
    let result = acl_has_other_allow(acl, true);
    unsafe { acl_free(acl) };
    result
}

/// True when a path grants another principal any permission at all, including
/// read access that a created entry would inherit.
pub(super) fn acl_has_any_other_allow(path: &Path) -> std::io::Result<bool> {
    let Some(acl) = acl_from_path(path)? else {
        return Ok(false);
    };
    let result = acl_has_other_allow(acl, false);
    unsafe { acl_free(acl) };
    result
}

/// Descriptor form of `acl_has_any_other_allow`, so the verdict describes the
/// open object rather than whatever the path names later. An ACL that cannot
/// be read counts as permissive.
pub(super) fn acl_has_any_other_allow_fd(fd: c_int) -> bool {
    let acl = unsafe { acl_get_fd_np(fd, ACL_TYPE_EXTENDED) };
    if acl.is_null() {
        return std::io::Error::last_os_error().raw_os_error() != Some(libc::ENOENT);
    }
    let result = acl_has_other_allow(acl, false).unwrap_or(true);
    unsafe { acl_free(acl) };
    result
}

fn acl_from_path(path: &Path) -> std::io::Result<Option<Acl>> {
    let path_text = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "path contains NUL"))?;
    let acl = unsafe { acl_get_file(path_text.as_ptr(), ACL_TYPE_EXTENDED) };
    if acl.is_null() {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ENOENT) && std::fs::symlink_metadata(path).is_ok() {
            return Ok(None);
        }
        return Err(error);
    }
    Ok(Some(acl))
}

fn acl_has_other_allow(acl: Acl, mutating_only: bool) -> std::io::Result<bool> {
    let mut entry_id = ACL_FIRST_ENTRY;
    loop {
        let mut entry = std::ptr::null_mut();
        match unsafe { acl_get_entry(acl, entry_id, &mut entry) } {
            0 => entry_id = ACL_NEXT_ENTRY,
            -1 if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINVAL) => {
                return Ok(false);
            }
            -1 => return Err(std::io::Error::last_os_error()),
            _ => {
                return Err(std::io::Error::other(
                    "acl_get_entry returned an invalid status",
                ));
            }
        }
        let mut tag = 0;
        if unsafe { acl_get_tag_type(entry, &mut tag) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        if tag != ACL_EXTENDED_ALLOW {
            continue;
        }
        if mutating_only {
            let mut permset = std::ptr::null_mut();
            if unsafe { acl_get_permset(entry, &mut permset) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if !permset_is_mutating(permset)? {
                continue;
            }
        }
        if !entry_names_current_user(entry)? {
            return Ok(true);
        }
    }
}

fn permset_is_mutating(permset: AclPermset) -> std::io::Result<bool> {
    for permission in [
        ACL_WRITE_DATA,
        ACL_DELETE,
        ACL_APPEND_DATA,
        ACL_DELETE_CHILD,
        ACL_WRITE_ATTRIBUTES,
        ACL_WRITE_EXTATTRIBUTES,
        ACL_WRITE_SECURITY,
        ACL_CHANGE_OWNER,
    ] {
        match unsafe { acl_get_perm_np(permset, permission) } {
            0 => {}
            1 => return Ok(true),
            _ => return Err(std::io::Error::last_os_error()),
        }
    }
    Ok(false)
}

fn entry_names_current_user(entry: AclEntry) -> std::io::Result<bool> {
    let qualifier = unsafe { acl_get_qualifier(entry) };
    if qualifier.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    let mut current_user = [0_u8; 16];
    let status = unsafe { mbr_uid_to_uuid(libc::geteuid(), current_user.as_mut_ptr()) };
    let owned = status == 0
        && unsafe { std::slice::from_raw_parts(qualifier.cast::<u8>(), 16) } == current_user;
    unsafe { acl_free(qualifier) };
    if status != 0 {
        return Err(std::io::Error::from_raw_os_error(status));
    }
    Ok(owned)
}
