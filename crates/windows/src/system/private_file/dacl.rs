//! The DACL every private file and directory is created with, and the
//! read-back that decides whether an existing one may be used.
//!
//! The DACL grants full control to `SYSTEM`, `BUILTIN\Administrators` and the
//! owner-eligible SIDs of this process's token. It is built here and applied
//! by the creation call itself, so a private object never exists with an ACE
//! inherited from its parent.
//!
//! [`inspect_private`] answers one question about an existing object: does its
//! DACL name only the accepted principals, and is it `SE_DACL_PROTECTED`?
//! Every write, append, lock and directory boundary needs the protected
//! answer, because an unprotected DACL keeps accepting inherited ACEs - a
//! retained `WRITE_DAC` handle on the parent can widen it *after* the check,
//! which for an append file means a later local user reads trace data written
//! later. [`require_protected_private`] refuses anything less,
//! [`ensure_protected_private`] promotes an inherited-but-private object that
//! an earlier release created, and [`require_private_principals`] is the
//! read-only shape: a read keeps no open write handle and admits no future
//! data, so the principals are the whole question there.

use std::fs::{File, OpenOptions};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::Path;

use windows_sys::Win32::Foundation::{HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_FILE_OBJECT};
use windows_sys::Win32::Security::{
    ACL, CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, GetAce, GetAclInformation,
    GetSecurityDescriptorControl, OBJECT_INHERIT_ACE, SE_DACL_PROTECTED,
    WinBuiltinAdministratorsSid, WinLocalSystemSid,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ALL_ACCESS, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, READ_CONTROL,
    WRITE_DAC,
};

use super::owner;
use crate::system::private_directory::{self, ProtectedAce, ProtectedAcl, ValidSid};
use crate::system::runtime::token_sid::{self, SidBuffer, TokenSource};

const ACE_FIXED_LEN: usize = 8;
const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;

/// The DACL a private directory is created with, inherited by the files and
/// directories created underneath it.
pub(super) fn directory_protected_acl() -> std::io::Result<ProtectedAcl> {
    protected_acl(CONTAINER_INHERIT_ACE | OBJECT_INHERIT_ACE)
}

/// The DACL a private file is created with. A file has no children, so it
/// carries no inheritance flags of its own.
pub(super) fn file_protected_acl() -> std::io::Result<ProtectedAcl> {
    protected_acl(0)
}

fn protected_acl(inheritance: u32) -> std::io::Result<ProtectedAcl> {
    let principals = principals()?;
    let aces = principals
        .iter()
        .map(|sid| {
            Ok(ProtectedAce {
                sid: ValidSid::new(sid.as_bytes())?,
                access: FILE_ALL_ACCESS,
                inheritance,
            })
        })
        .collect::<std::io::Result<Vec<_>>>()?;
    ProtectedAcl::new(&aces)
}

/// What an existing private object's DACL currently is: either already the
/// protected private shape, or private in its principals while still accepting
/// inherited ACEs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DaclState {
    ProtectedPrivate,
    InheritedPrivate,
}

/// Requires the handle's DACL to grant only the accepted principals *and* to
/// be `SE_DACL_PROTECTED`. Used where the object must already be sound: a
/// component that appeared below the private boundary during a creation race,
/// an append target, which keeps receiving data, and the object a replace just
/// produced.
pub(super) fn require_protected_private(handle: &File) -> std::io::Result<()> {
    match inspect_private(handle)? {
        DaclState::ProtectedPrivate => Ok(()),
        DaclState::InheritedPrivate => Err(denied(
            "private file DACL is not protected, so permissions inherited from its parent can \
             still reach it",
        )),
    }
}

/// Requires the handle's DACL to grant only the accepted principals, accepting
/// either state. For a read of a file that already exists, and for a
/// destination an atomic write is about to supersede by name; anything that
/// appends, locks, or admits a directory needs the protected shape.
pub(super) fn require_private_principals(handle: &File) -> std::io::Result<()> {
    inspect_private(handle).map(|_| ())
}

/// Requires the object to end up `SE_DACL_PROTECTED` before the caller uses it.
///
/// Only two kinds of object are ever promoted here, and neither can hand an
/// attacker the data it is after: a directory, whose children are created with
/// their own protected DACL, and a zero-byte lock file, which holds no data at
/// all. A file that holds or will hold data is never promoted - a retained
/// handle on the parent can read it, and rewriting its DACL cannot take that
/// access away - so an append target fails closed instead, and an atomic write
/// supersedes the name with a file that was created protected.
///
/// The object an earlier release created often carries the private principals
/// through inheritance and nothing else, which is the shape an in-place upgrade
/// leaves behind. That one is promoted: re-opened with `WRITE_DAC` and
/// re-inspected on that handle, so a swap between the caller's open and this
/// one cannot make the promotion re-author something it did not just check, and
/// then given the same DACL by `apply_to_handle`. An object naming any other
/// principal is refused by `inspect_private` before this opens anything.
pub(super) fn ensure_protected_private(
    handle: &File,
    path: &Path,
    is_directory: bool,
) -> std::io::Result<()> {
    if inspect_private(handle)? == DaclState::ProtectedPrivate {
        return Ok(());
    }
    let writable = open_for_promotion(path, is_directory)?;
    require_same_kind(&writable, is_directory)?;
    owner::require_owned_by_eligible_principal(&writable, "a private object to promote")?;
    if inspect_private(&writable)? == DaclState::InheritedPrivate {
        let acl = if is_directory {
            directory_protected_acl()?
        } else {
            file_protected_acl()?
        };
        acl.apply_to_handle(&writable)?;
    }
    require_protected_private(handle)
}

fn open_for_promotion(path: &Path, is_directory: bool) -> std::io::Result<File> {
    let mut flags = FILE_FLAG_OPEN_REPARSE_POINT;
    if is_directory {
        flags |= FILE_FLAG_BACKUP_SEMANTICS;
    }
    OpenOptions::new()
        .access_mode(READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES)
        .share_mode(super::SHARED_OPEN)
        .custom_flags(flags)
        .open(private_directory::verbatim_path(path)?)
}

/// Requires the re-opened object to be the kind the caller named and not a
/// reparse point, so a swap cannot point the promotion at a link.
fn require_same_kind(handle: &File, is_directory: bool) -> std::io::Result<()> {
    let attributes = handle.metadata()?.file_attributes();
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (attributes & FILE_ATTRIBUTE_DIRECTORY != 0) != is_directory
    {
        return Err(denied(
            "the private object to promote is a reparse point or changed kind",
        ));
    }
    Ok(())
}

/// One `GetSecurityInfo` read for every shape above, the one place the
/// descriptor is freed, and the one place a missing DACL is a refusal rather
/// than an empty grant list.
pub(super) fn inspect_private(handle: &File) -> std::io::Result<DaclState> {
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut descriptor: *mut core::ffi::c_void = std::ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            handle.as_raw_handle() as HANDLE,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != 0 {
        return Err(std::io::Error::from_raw_os_error(status as i32));
    }
    let result = if dacl.is_null() {
        Err(denied("private file has no DACL"))
    } else {
        principals()
            .and_then(|accepted| grants_only(dacl, &accepted))
            .and_then(|()| state(descriptor))
    };
    if !descriptor.is_null() {
        unsafe { LocalFree(descriptor) };
    }
    result
}

/// Reads the descriptor's control word. The descriptor is never null here: it
/// is the same allocation the DACL above came from.
fn state(descriptor: *mut core::ffi::c_void) -> std::io::Result<DaclState> {
    let mut control = 0_u16;
    let mut revision = 0_u32;
    if unsafe { GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(match control & SE_DACL_PROTECTED {
        0 => DaclState::InheritedPrivate,
        _ => DaclState::ProtectedPrivate,
    })
}

fn principals() -> std::io::Result<Vec<SidBuffer>> {
    let mut principals = vec![
        SidBuffer::well_known(WinLocalSystemSid)?,
        SidBuffer::well_known(WinBuiltinAdministratorsSid)?,
        token_sid::token_user_sid(TokenSource::CurrentProcess)?,
    ];
    principals.extend(owner::process_owner_eligible_sids()?.entries());
    Ok(principals)
}

fn grants_only(acl: *const ACL, accepted: &[SidBuffer]) -> std::io::Result<()> {
    let mut info = windows_sys::Win32::Security::ACL_SIZE_INFORMATION::default();
    if unsafe {
        GetAclInformation(
            acl,
            (&raw mut info).cast(),
            size_of_val(&info) as u32,
            windows_sys::Win32::Security::AclSizeInformation,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    for index in 0..info.AceCount {
        let mut ace: *mut core::ffi::c_void = std::ptr::null_mut();
        if unsafe { GetAce(acl, index, &mut ace) } == 0 || ace.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let mut header = [0_u8; ACE_FIXED_LEN];
        unsafe {
            std::ptr::copy_nonoverlapping(ace.cast::<u8>(), header.as_mut_ptr(), header.len())
        };
        let ace_size = u16::from_le_bytes([header[2], header[3]]) as usize;
        if header[0] != ACCESS_ALLOWED_ACE_TYPE || ace_size < ACE_FIXED_LEN + 8 {
            return Err(denied("private file DACL grants an untrusted principal"));
        }
        let sid = unsafe {
            SidBuffer::copied_from_valid_with_limit(
                ace.cast::<u8>().add(ACE_FIXED_LEN).cast(),
                ace_size - ACE_FIXED_LEN,
            )?
        };
        if !accepted.iter().any(|candidate| candidate.matches(&sid)) {
            return Err(denied("private file DACL grants an untrusted principal"));
        }
    }
    Ok(())
}

fn denied(message: &'static str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::PermissionDenied, message)
}
