//! Creation-time protected DACLs for private directories and files.
//!
//! A Windows object created without a security descriptor inherits every
//! inheritable ACE of its parent, and an access check binds to the handle at
//! open time: replacing the DACL afterwards cannot revoke a handle another
//! principal already holds. Creation therefore hands the kernel an
//! `SE_DACL_PROTECTED` descriptor, so the object never exists with an
//! inherited ACE for anyone to retain.
//!
//! [`ProtectedAcl`] states the allow-ACEs explicitly - a validated SID, an
//! access mask and inheritance flags per entry - so one builder serves both a
//! private state-root directory and a machine-wide container that must stay
//! traversable but undeletable for other accounts. A [`ValidSid`] is the only
//! way a principal enters the DACL, so no raw pointer crosses this safe API.
//! Every path is addressed in the form [`win32_path`] builds, so a name longer
//! than `MAX_PATH` is reachable and `.`, `..` and `/` resolve first.
//!
//! [`create_protected`] and [`create_protected_file`] ignore the descriptor
//! for an object that already exists, exactly as Windows does;
//! [`ProtectedAcl::apply_to_handle`] re-authors one a caller has validated.

mod win32_path;

pub(crate) use win32_path::{verbatim_path, wide_null};

use std::fs::{File, OpenOptions};
use std::io::ErrorKind;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, RawHandle};
use std::path::Path;

use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::Authorization::{SE_FILE_OBJECT, SetSecurityInfo};
use windows_sys::Win32::Security::{
    ACL, ACL_REVISION, AddAccessAllowedAceEx, DACL_SECURITY_INFORMATION, InitializeAcl,
    InitializeSecurityDescriptor, IsValidSid, PROTECTED_DACL_SECURITY_INFORMATION, PSID,
    SE_DACL_PROTECTED, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR, SetSecurityDescriptorControl,
    SetSecurityDescriptorDacl,
};
use windows_sys::Win32::Storage::FileSystem::{
    CREATE_NEW, CreateDirectoryW, CreateFileW, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT,
};

const ACL_HEADER_LEN: usize = 8;
const ACE_FIXED_LEN: usize = 8;
const SECURITY_DESCRIPTOR_REVISION: u32 = 1;
const SID_HEADER_LEN: usize = 8;
const SID_REVISION: u8 = 1;
const MAX_SUB_AUTHORITIES: usize = 15;
const NO_FOLLOW_DIRECTORY_FLAGS: u32 = FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS;

/// A SID whose layout was checked here and whose bytes live in 4-byte aligned
/// storage, so every Win32 call that reads it is handed a complete, aligned
/// SID rather than a pointer of unknown provenance.
#[derive(Debug)]
pub(crate) struct ValidSid {
    storage: Vec<u32>,
}

impl ValidSid {
    /// Copies `bytes` after checking the SID header itself: revision 1, at
    /// most 15 sub-authorities, and a length of exactly `8 + 4 * count`.
    /// Win32 is then asked to confirm that copy — never to discover its
    /// length, and never to read a byte this slice does not hold.
    pub(crate) fn new(bytes: &[u8]) -> std::io::Result<Self> {
        let length = sid_length(bytes)?;
        let mut storage = vec![0_u32; length / size_of::<u32>()];
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), storage.as_mut_ptr().cast::<u8>(), length)
        };
        if unsafe { IsValidSid(storage.as_mut_ptr().cast()) } == 0 {
            return Err(invalid_input("a protected ACE names a SID Win32 refuses"));
        }
        Ok(Self { storage })
    }

    fn as_psid(&self) -> PSID {
        self.storage.as_ptr().cast_mut().cast()
    }

    fn len(&self) -> usize {
        self.storage.len() * size_of::<u32>()
    }
}

/// The length a SID of these bytes declares, refusing a slice that is not one
/// complete revision-1 SID.
fn sid_length(bytes: &[u8]) -> std::io::Result<usize> {
    if bytes.len() < SID_HEADER_LEN {
        return Err(invalid_input("a protected ACE names a truncated SID"));
    }
    if bytes[0] != SID_REVISION {
        return Err(invalid_input(
            "a protected ACE names a SID of an unknown revision",
        ));
    }
    let sub_authorities = usize::from(bytes[1]);
    if sub_authorities > MAX_SUB_AUTHORITIES {
        return Err(invalid_input(
            "a protected ACE names a SID with too many sub-authorities",
        ));
    }
    let length = SID_HEADER_LEN + sub_authorities * size_of::<u32>();
    if length != bytes.len() {
        return Err(invalid_input(
            "a protected ACE names a SID whose measured length is not its slice",
        ));
    }
    Ok(length)
}

/// One allow-ACE of a protected DACL: the principal, the access it is granted,
/// and the inheritance flags it carries to children.
pub(crate) struct ProtectedAce {
    pub(crate) sid: ValidSid,
    pub(crate) access: u32,
    pub(crate) inheritance: u32,
}

/// An absolute-form security descriptor whose DACL is exactly the given ACEs
/// and is protected against inheritance.
///
/// Each SID is copied into the descriptor when it is built, so the
/// [`ProtectedAce`] list need only outlive that call.
pub(crate) struct ProtectedAcl {
    _storage: Vec<u64>,
    descriptor: SECURITY_DESCRIPTOR,
}

impl ProtectedAcl {
    /// Builds the descriptor and its DACL, or refuses when the ACE list is
    /// empty (which would deny every principal) or the ACL cannot be sized.
    pub(crate) fn new(aces: &[ProtectedAce]) -> std::io::Result<Self> {
        if aces.is_empty() {
            return Err(invalid_input(
                "a protected DACL must grant at least one principal",
            ));
        }
        let acl_len = aces.iter().try_fold(ACL_HEADER_LEN, |total, ace| {
            total
                .checked_add(ACE_FIXED_LEN + ace.sid.len())
                .ok_or_else(|| invalid_input("a protected DACL does not fit in one ACL"))
        })?;
        let acl_len = u32::try_from(acl_len)
            .map_err(|_| invalid_input("a protected DACL does not fit in one ACL"))?;
        let mut storage = vec![0_u64; (acl_len as usize).div_ceil(size_of::<u64>())];
        let acl = storage.as_mut_ptr().cast::<ACL>();
        win32(unsafe { InitializeAcl(acl, acl_len, ACL_REVISION) })?;
        for ace in aces {
            win32(unsafe {
                AddAccessAllowedAceEx(
                    acl,
                    ACL_REVISION,
                    ace.inheritance,
                    ace.access,
                    ace.sid.as_psid(),
                )
            })?;
        }
        let mut descriptor = SECURITY_DESCRIPTOR::default();
        let raw_descriptor = &raw mut descriptor;
        win32(unsafe {
            InitializeSecurityDescriptor(raw_descriptor.cast(), SECURITY_DESCRIPTOR_REVISION)
        })?;
        win32(unsafe { SetSecurityDescriptorDacl(raw_descriptor.cast(), 1, acl, 0) })?;
        win32(unsafe {
            SetSecurityDescriptorControl(
                raw_descriptor.cast(),
                SE_DACL_PROTECTED,
                SE_DACL_PROTECTED,
            )
        })?;
        Ok(Self {
            _storage: storage,
            descriptor,
        })
    }

    /// Applies this DACL to an existing object through `handle`, replacing
    /// whatever DACL it carries and protecting the replacement from
    /// inheritance. Callers have already established that the object's current
    /// DACL names only the principals stated here.
    pub(crate) fn apply_to_handle(&self, handle: &File) -> std::io::Result<()> {
        let status = unsafe {
            SetSecurityInfo(
                handle.as_raw_handle(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                self._storage.as_ptr().cast_mut().cast(),
                std::ptr::null_mut(),
            )
        };
        match status {
            0 => Ok(()),
            code => Err(std::io::Error::from_raw_os_error(code as i32)),
        }
    }

    fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: std::ptr::from_ref(&self.descriptor).cast_mut().cast(),
            bInheritHandle: 0,
        }
    }
}

/// Creates `path` with `acl` applied at creation, and reports whether it was
/// created: an existing directory is left untouched and answered `Ok(false)`.
pub(crate) fn create_protected(path: &Path, acl: &ProtectedAcl) -> std::io::Result<bool> {
    let wide = wide_null(path)?;
    let attributes = acl.attributes();
    if unsafe { CreateDirectoryW(wide.as_ptr(), &attributes) } != 0 {
        note_created(path);
        return Ok(true);
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_ALREADY_EXISTS as i32) {
        return Ok(false);
    }
    Err(error)
}

/// Creates `path` with `acl` applied at creation. Windows ignores the
/// descriptor when the disposition opens an object that already exists, so
/// callers validate an existing file on their own.
pub(crate) fn create_protected_file(
    path: &Path,
    access: u32,
    share: u32,
    disposition: u32,
    flags: u32,
    acl: &ProtectedAcl,
) -> std::io::Result<File> {
    let wide = wide_null(path)?;
    let attributes = acl.attributes();
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            access,
            share,
            &attributes,
            disposition,
            flags,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error());
    }
    if disposition == CREATE_NEW {
        note_created(path);
    }
    Ok(unsafe { File::from_raw_handle(handle as RawHandle) })
}

/// Opens `path` as a directory without following a reparse point. The share
/// mode decides whether the open also pins the name: a mode that omits
/// `FILE_SHARE_DELETE` makes a rename or delete of the directory fail while
/// the handle lives.
pub(crate) fn pin_directory_no_follow(
    path: &Path,
    access: u32,
    share: u32,
) -> std::io::Result<File> {
    OpenOptions::new()
        .access_mode(access)
        .share_mode(share)
        .custom_flags(NO_FOLLOW_DIRECTORY_FLAGS)
        .open(verbatim_path(path)?)
}

/// Requires the handle's final path to be `expected`, so no component of the
/// path resolved through a reparse point.
///
/// Shared with the interaction lease, which validates its lock directory by
/// path before the lock is opened; the private-file walk pins every component
/// itself and does not need this second answer.
pub(crate) fn validate_final_path(handle: &File, expected: &Path) -> std::io::Result<()> {
    let actual = win32_path::final_name(handle)?;
    let expected = win32_path::kernel_name(expected)?;
    if actual.len() == expected.len()
        && actual
            .iter()
            .zip(&expected)
            .all(|(&a, &b)| ascii_lower(a) == ascii_lower(b))
    {
        return Ok(());
    }
    Err(std::io::Error::new(
        ErrorKind::PermissionDenied,
        "the path resolves through a reparse point somewhere on its way",
    ))
}

fn ascii_lower(unit: u16) -> u16 {
    if (b'A' as u16..=b'Z' as u16).contains(&unit) {
        unit + 32
    } else {
        unit
    }
}

/// Maps a Win32 `BOOL` to a result, reading the thread's last error on failure.
fn win32(ok: i32) -> std::io::Result<()> {
    match ok {
        0 => Err(std::io::Error::last_os_error()),
        _ => Ok(()),
    }
}

pub(super) fn invalid_input(message: impl Into<String>) -> std::io::Error {
    std::io::Error::new(ErrorKind::InvalidData, message.into())
}

#[cfg(test)]
type CreateObserver = std::cell::RefCell<Option<Box<dyn FnMut(&Path)>>>;

#[cfg(test)]
thread_local! {
    static CREATE_OBSERVER: CreateObserver = const { std::cell::RefCell::new(None) };
}

/// Whether the handle's stored DACL is `SE_DACL_PROTECTED`, so no inheritable
/// ACE of the object's parent was ever merged into it.
#[cfg(test)]
pub(crate) fn dacl_is_protected(handle: &File) -> std::io::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_FILE_OBJECT};
    use windows_sys::Win32::Security::{DACL_SECURITY_INFORMATION, SECURITY_DESCRIPTOR_RELATIVE};

    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut descriptor: *mut core::ffi::c_void = std::ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            handle.as_raw_handle(),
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
    if descriptor.is_null() {
        return Err(std::io::Error::new(
            ErrorKind::InvalidData,
            "the security descriptor read-back returned nothing",
        ));
    }
    let relative = descriptor.cast::<SECURITY_DESCRIPTOR_RELATIVE>();
    let protected = unsafe { (*relative).Control & SE_DACL_PROTECTED != 0 };
    unsafe { LocalFree(descriptor) };
    Ok(protected)
}

/// Test-only seam: `observer` runs the instant an object this module created
/// exists, before any other instruction of the caller, which is the only
/// moment that can distinguish a DACL applied at creation from one added
/// afterwards.
#[cfg(test)]
pub(crate) fn with_create_observer<R>(
    observer: impl FnMut(&Path) + 'static,
    run: impl FnOnce() -> R,
) -> R {
    CREATE_OBSERVER.with(|slot| {
        let previous = slot.borrow_mut().replace(Box::new(observer));
        let result = run();
        *slot.borrow_mut() = previous;
        result
    })
}

#[cfg(test)]
fn note_created(path: &Path) {
    let Some(mut observer) = CREATE_OBSERVER.with(|slot| slot.borrow_mut().take()) else {
        return;
    };
    observer(path);
    CREATE_OBSERVER.with(|slot| *slot.borrow_mut() = Some(observer));
}

#[cfg(not(test))]
fn note_created(_path: &Path) {}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
