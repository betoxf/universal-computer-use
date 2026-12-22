//! The two DACL shapes the lease needs, and the read-back that decides whether
//! a directory may be trusted.
//!
//! The lease folder and the lock file inside it belong to one account: `SYSTEM`,
//! `BUILTIN\Administrators` and this token's user, and nobody else. Both are
//! created `SE_DACL_PROTECTED`, so no ACE inherited from the profile directory
//! above can ever reach them.
//!
//! The profile directory itself is not this code's to create or re-author, so it
//! is only read: no account outside those same three may hold a right there that
//! could delete the lease folder, create inside it, re-point it, or re-author it.

use std::fs::File;
use std::io::ErrorKind;
use std::os::windows::io::AsRawHandle;

use windows_sys::Win32::Foundation::{GENERIC_ALL, GENERIC_WRITE, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_FILE_OBJECT};
use windows_sys::Win32::Security::{
    ACL, CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, GetAce, GetAclInformation,
    INHERIT_ONLY_ACE, OBJECT_INHERIT_ACE, SE_DACL_PROTECTED, SECURITY_DESCRIPTOR_RELATIVE,
    WinCreatorOwnerRightsSid,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ADD_FILE, FILE_ADD_SUBDIRECTORY, FILE_ALL_ACCESS, FILE_DELETE_CHILD,
    FILE_WRITE_ATTRIBUTES, WRITE_DAC, WRITE_OWNER,
};

use super::sid::{self, SidBuffer};
use crate::system::private_directory::{ProtectedAce, ProtectedAcl, ValidSid};
use crate::system::private_file::owner;

const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
const ACCESS_DENIED_ACE_TYPE: u8 = 1;
const ACE_FIXED_LEN: usize = 8;
const ACCESS_MASK_OFFSET: usize = 4;
const INHERIT_BOTH: u32 = CONTAINER_INHERIT_ACE | OBJECT_INHERIT_ACE;

/// What the profile directory must not hand another account: the rights that
/// delete the lease folder or what is inside it, create inside it, re-point it at
/// a junction, or rewrite its DACL or owner.
///
/// `FILE_ADD_SUBDIRECTORY` and `FILE_WRITE_ATTRIBUTES` are both here because
/// Windows lets `FSCTL_SET_REPARSE_POINT` through on either of them alone, which
/// is what made a shared parent directory unanchorable.
pub(super) const FOREIGN_MUTATION_ACCESS: u32 = DELETE
    | FILE_DELETE_CHILD
    | WRITE_DAC
    | WRITE_OWNER
    | FILE_ADD_FILE
    | FILE_ADD_SUBDIRECTORY
    | FILE_WRITE_ATTRIBUTES
    | GENERIC_WRITE
    | GENERIC_ALL;

/// The per-user lease folder's DACL, applied at creation and inherited by the
/// lock file created inside it.
pub(super) fn leaf_directory_acl() -> std::io::Result<ProtectedAcl> {
    let [system, administrators, token_user] = three_principals()?;
    acl(&[
        (system, FILE_ALL_ACCESS, INHERIT_BOTH),
        (administrators, FILE_ALL_ACCESS, INHERIT_BOTH),
        (token_user, FILE_ALL_ACCESS, INHERIT_BOTH),
    ])
}

/// The lock file's DACL, applied at creation. A file has no children, so it
/// carries no inheritance flags of its own.
pub(super) fn lock_file_acl() -> std::io::Result<ProtectedAcl> {
    let [system, administrators, token_user] = three_principals()?;
    acl(&[
        (system, FILE_ALL_ACCESS, 0),
        (administrators, FILE_ALL_ACCESS, 0),
        (token_user, FILE_ALL_ACCESS, 0),
    ])
}

fn three_principals() -> std::io::Result<[&'static SidBuffer; 3]> {
    Ok([
        sid::well_known_system_sid()?,
        sid::well_known_administrators_sid()?,
        sid::process_token_user_sid()?,
    ])
}

fn acl(entries: &[(&SidBuffer, u32, u32)]) -> std::io::Result<ProtectedAcl> {
    let aces = entries
        .iter()
        .map(|(sid, access, inheritance)| {
            Ok(ProtectedAce {
                sid: ValidSid::new(sid.as_bytes())?,
                access: *access,
                inheritance: *inheritance,
            })
        })
        .collect::<std::io::Result<Vec<_>>>()?;
    ProtectedAcl::new(&aces)
}

/// One allow-ACE as the read-back sees it: the principal, the access it is
/// granted, and its flags (inheritance, and whether it is inherit-only).
pub(super) struct AceView {
    pub(super) sid: SidBuffer,
    pub(super) access: u32,
    pub(super) flags: u32,
}

/// Runs `read` over the handle's DACL and its protected bit, freeing the
/// descriptor afterwards.
///
/// The descriptor is the only allocation `GetSecurityInfo` owns here, so this is
/// the one place that frees it, and the one place that decides a missing DACL is
/// a refusal rather than an empty grant list.
pub(super) fn with_dacl<R>(
    handle: &File,
    read: impl FnOnce(*const ACL, bool) -> std::io::Result<R>,
) -> std::io::Result<R> {
    let mut acl: *mut ACL = std::ptr::null_mut();
    let mut descriptor: *mut core::ffi::c_void = std::ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            handle.as_raw_handle() as HANDLE,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut acl,
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != 0 {
        return Err(std::io::Error::from_raw_os_error(status as i32));
    }
    let result = if acl.is_null() {
        Err(permission_denied("the lock directory has no DACL at all"))
    } else {
        protected(descriptor).and_then(|protected| read(acl, protected))
    };
    if !descriptor.is_null() {
        unsafe { LocalFree(descriptor) };
    }
    result
}

/// Whether the descriptor `with_dacl` allocated carries `SE_DACL_PROTECTED`.
fn protected(descriptor: *const core::ffi::c_void) -> std::io::Result<bool> {
    let relative = descriptor.cast::<SECURITY_DESCRIPTOR_RELATIVE>();
    Ok(unsafe { (*relative).Control } & SE_DACL_PROTECTED != 0)
}

/// Every allow-ACE of `acl`, refusing an entry that is not one so a deny or
/// audit entry can never be read as consent.
pub(super) fn aces(acl: *const ACL) -> std::io::Result<Vec<AceView>> {
    read_aces(acl, false)
}

fn read_aces(acl: *const ACL, skip_denied: bool) -> std::io::Result<Vec<AceView>> {
    if acl.is_null() {
        return Err(std::io::Error::from(ErrorKind::InvalidInput));
    }
    let count = ace_count(acl)?;
    let mut views = Vec::with_capacity(count as usize);
    for index in 0..count {
        let mut ace: *mut core::ffi::c_void = std::ptr::null_mut();
        if unsafe { GetAce(acl, index, &mut ace) } == 0 || ace.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let mut header = [0_u8; ACE_FIXED_LEN];
        unsafe {
            std::ptr::copy_nonoverlapping(ace.cast::<u8>(), header.as_mut_ptr(), header.len())
        };
        let size = u16::from_le_bytes([header[2], header[3]]) as usize;
        if skip_denied && header[0] == ACCESS_DENIED_ACE_TYPE && size >= ACE_FIXED_LEN + 8 {
            continue;
        }
        if header[0] != ACCESS_ALLOWED_ACE_TYPE || size < ACE_FIXED_LEN + 8 {
            return Err(permission_denied(
                "the lock directory DACL carries an entry that is not an allow-grant",
            ));
        }
        let mask = [
            header[ACCESS_MASK_OFFSET],
            header[ACCESS_MASK_OFFSET + 1],
            header[ACCESS_MASK_OFFSET + 2],
            header[ACCESS_MASK_OFFSET + 3],
        ];
        let sid = unsafe {
            SidBuffer::copied_from_valid_with_limit(
                ace.cast::<u8>().add(ACE_FIXED_LEN).cast(),
                size - ACE_FIXED_LEN,
            )?
        };
        views.push(AceView {
            sid,
            access: u32::from_le_bytes(mask),
            flags: u32::from(header[1]),
        });
    }
    Ok(views)
}

/// Requires the lease folder's DACL to be protected and to name only `SYSTEM`,
/// `BUILTIN\Administrators` and the token user. This code creates the folder
/// alone, so the inherited shape has no legitimate meaning there.
pub(super) fn require_leaf(acl: *const ACL, protected: bool) -> std::io::Result<()> {
    if !protected {
        return Err(permission_denied(
            "the lock directory DACL is not protected, so inherited permissions can still reach it",
        ));
    }
    require_lock_dacl(acl, protected)
}

/// Requires the lock file's DACL to carry only allow entries for `SYSTEM`,
/// `BUILTIN\Administrators`, and the token user. Accepts both the explicitly
/// protected lock file this code creates and one inherited from the verified
/// `SE_DACL_PROTECTED` lease folder.
pub(super) fn require_lock_dacl(acl: *const ACL, _protected: bool) -> std::io::Result<()> {
    let accepted = three_principals()?;
    for ace in aces(acl)? {
        if !accepted.iter().any(|candidate| candidate.matches(&ace.sid)) {
            return Err(permission_denied(
                "the lock directory DACL grants a principal outside {SYSTEM, BUILTIN\\Administrators, token user}",
            ));
        }
    }
    Ok(())
}

/// Requires that no allow-ACE effective on the object hands a principal outside
/// `SYSTEM`, `BUILTIN\Administrators`, `OWNER RIGHTS` (whose owner is already
/// verified trusted), and this token's owner-eligible SIDs any bit of
/// [`FOREIGN_MUTATION_ACCESS`].
///
/// Deny-ACEs only restrict access and inherit-only ACEs apply only to newly
/// created children (which this code creates `SE_DACL_PROTECTED`), so neither
/// can grant a foreign account mutation rights on the profile directory itself.
pub(super) fn require_no_foreign_mutation(
    acl: *const ACL,
    _protected: bool,
) -> std::io::Result<()> {
    let system = sid::well_known_system_sid()?;
    let administrators = sid::well_known_administrators_sid()?;
    let owner_rights = SidBuffer::well_known(WinCreatorOwnerRightsSid)?;
    let current = owner::process_owner_eligible_sids()?;
    for ace in read_aces(acl, true)? {
        if ace.flags & INHERIT_ONLY_ACE != 0 || ace.access & FOREIGN_MUTATION_ACCESS == 0 {
            continue;
        }
        if system.matches(&ace.sid)
            || administrators.matches(&ace.sid)
            || owner_rights.matches(&ace.sid)
            || current.contains(&ace.sid)
        {
            continue;
        }
        return Err(permission_denied(
            "the profile directory lets another account delete, create inside, or re-author this \
             user's lease folder",
        ));
    }
    Ok(())
}

fn ace_count(acl: *const ACL) -> std::io::Result<u32> {
    let mut info = windows_sys::Win32::Security::ACL_SIZE_INFORMATION::default();
    let ok = unsafe {
        GetAclInformation(
            acl,
            (&raw mut info).cast(),
            size_of::<windows_sys::Win32::Security::ACL_SIZE_INFORMATION>() as u32,
            windows_sys::Win32::Security::AclSizeInformation,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(info.AceCount)
}

fn permission_denied(message: &'static str) -> std::io::Error {
    std::io::Error::new(ErrorKind::PermissionDenied, message)
}
