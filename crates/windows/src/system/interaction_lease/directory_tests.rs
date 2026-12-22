use std::fs::OpenOptions;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{HANDLE, LUID};
use windows_sys::Win32::Security::Authorization::{SE_FILE_OBJECT, SetSecurityInfo};
use windows_sys::Win32::Security::{
    LUID_AND_ATTRIBUTES, OWNER_SECURITY_INFORMATION, SE_PRIVILEGE_ENABLED, SE_RESTORE_NAME,
    TOKEN_PRIVILEGES, WinBuiltinGuestsSid,
};
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;

use super::sid::{self, SidBuffer};
use super::{dacl, directory, tests::leaf_path, tests::scratch_root};
use crate::system::private_directory;
use crate::system::private_file::tests::create_junction;

fn private_leaf(root: &Path) -> PathBuf {
    let leaf = leaf_path(root);
    let acl = dacl::leaf_directory_acl().expect("the leaf DACL must be buildable");
    private_directory::create_protected(&leaf, &acl).expect("the leaf fixture must be creatable");
    leaf
}

fn open_backup_semantics(path: &Path) -> std::fs::File {
    OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .access_mode(
            windows_sys::Win32::Storage::FileSystem::FILE_GENERIC_READ
                | windows_sys::Win32::Storage::FileSystem::READ_CONTROL
                | windows_sys::Win32::Storage::FileSystem::WRITE_DAC
                | windows_sys::Win32::Storage::FileSystem::WRITE_OWNER,
        )
        .open(path)
        .unwrap()
}

fn set_owner(path: &Path, owner: &SidBuffer) {
    let handle = open_backup_semantics(path);
    let raw: HANDLE = handle.as_raw_handle();
    let status = unsafe {
        SetSecurityInfo(
            raw,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            owner.as_psid(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(status, 0, "SetSecurityInfo(owner) failed: {status}");
}

fn read_owner(path: &Path) -> SidBuffer {
    let handle = open_backup_semantics(path);
    crate::system::runtime::token_sid::read_owner_sid(&handle)
        .expect("GetSecurityInfo(owner) must succeed")
}

/// Enables a privilege already present-but-disabled on this process's token,
/// the way an elevated Administrator's `SeRestorePrivilege` normally sits -
/// needed only for the unrelated-SID owner leg, which sets ownership to a
/// SID outside this process's own token.
fn enable_privilege(name: windows_sys::core::PCWSTR) {
    use windows_sys::Win32::Security::LookupPrivilegeValueW;

    let token = sid::open_process_token_for_adjust().unwrap();
    let mut luid = LUID::default();
    let looked_up = unsafe { LookupPrivilegeValueW(std::ptr::null(), name, &mut luid) };
    assert_ne!(looked_up, 0, "LookupPrivilegeValueW failed");
    let privileges = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [LUID_AND_ATTRIBUTES {
            Luid: luid,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };
    let adjusted = unsafe {
        windows_sys::Win32::Security::AdjustTokenPrivileges(
            token,
            0,
            &privileges,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_ne!(adjusted, 0, "AdjustTokenPrivileges failed");
    unsafe {
        windows_sys::Win32::Foundation::CloseHandle(token);
    }
}

/// A leaf whose owner is exactly `TokenOwner` (constructed explicitly, not
/// read off ambient directory-creation behavior): measured on the boxes this
/// suite runs against, this process's `TokenOwner` is the well-known
/// `BUILTIN\Administrators` SID while its `TokenUser` is the distinct
/// machine-local RID-500 account SID - the split-token shape an elevated
/// Administrator process actually carries here. The owner is set explicitly
/// so the assertion pins the `TokenOwner` branch of the owner check
/// regardless of what ambient creation happens to produce on the box the
/// suite runs on.
#[test]
fn a_directory_owned_by_token_owner_is_accepted() {
    let root = scratch_root("owner-token-owner");
    let leaf = private_leaf(&root);
    let token_owner = sid::process_token_owner_sid().unwrap();
    set_owner(&leaf, token_owner);

    directory::ensure_private(&root)
        .expect("a directory owned by this process's TokenOwner must be accepted");
    assert!(
        read_owner(&leaf).matches(token_owner),
        "acceptance must not have silently changed the owner it accepted"
    );
    std::fs::remove_dir_all(&root).unwrap();
}

/// A directory owned by `TokenUser` is accepted independently of
/// `TokenOwner`. On the boxes this suite runs against the two SIDs are
/// distinct (see the sibling `TokenOwner` test's doc comment), so this test
/// and that one each pin their own named branch of the owner check against
/// each other rather than sharing one accidental pass;
/// `a_directory_owned_by_an_unrelated_sid_is_refused` is what proves the
/// check refuses a SID that is neither.
#[test]
fn a_directory_owned_by_token_user_is_accepted() {
    let root = scratch_root("owner-token-user");
    let leaf = private_leaf(&root);
    let token_user = sid::process_token_user_sid().unwrap();
    set_owner(&leaf, token_user);

    directory::ensure_private(&root)
        .expect("a directory owned by this process's TokenUser must be accepted");
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_directory_owned_by_an_unrelated_sid_is_refused() {
    let root = scratch_root("owner-unrelated");
    let leaf = private_leaf(&root);
    enable_privilege(SE_RESTORE_NAME);
    let guests = SidBuffer::well_known(WinBuiltinGuestsSid).unwrap();
    set_owner(&leaf, &guests);

    let error = directory::ensure_private(&root).expect_err("an unrelated owner must be refused");
    assert_eq!(error.code, agent_desktop_core::ErrorCode::Internal);
    assert_eq!(
        error.details.as_ref().unwrap()["kind"],
        "lease_directory_untrusted"
    );
    std::fs::remove_dir_all(&root).unwrap();
}

/// The leaf is created atomically, so it can never inherit a grant; what is
/// left to refuse is an existing leaf whose DACL names an unacceptable
/// principal. **Invert-verified**: relaxing `dacl::require_leaf`'s accepted
/// set to also allow `BUILTIN\Users` makes this test fail.
#[test]
fn a_leaf_directory_that_grants_users_is_refused() {
    let root = scratch_root("dacl-users");
    let leaf = private_leaf(&root);
    let path = leaf.to_string_lossy().into_owned();
    icacls(&[&path, "/grant", "*S-1-5-32-545:(OI)(CI)(RX)"]);

    let error = directory::ensure_private(&root).expect_err("a BUILTIN\\Users ACE must be refused");
    assert_eq!(error.code, agent_desktop_core::ErrorCode::Internal);
    assert_eq!(
        error.details.as_ref().unwrap()["kind"],
        "lease_directory_untrusted"
    );
    icacls(&[&path, "/remove:g", "*S-1-5-32-545"]);
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn a_reparse_leaf_inserted_before_leaf_creation_is_refused() {
    let root = scratch_root("junction-race-root");
    let target_root = scratch_root("junction-race-target");
    let leaf = leaf_path(&root);

    let raced =
        directory::with_create_race(&leaf, &target_root, || directory::ensure_private(&root));
    let error = raced.expect_err("the raced junction must fail validation");
    assert_eq!(error.code, agent_desktop_core::ErrorCode::Internal);
    assert_eq!(
        error.details.as_ref().unwrap()["kind"],
        "lease_directory_untrusted"
    );

    assert!(
        !target_root
            .join(super::directory::leaf_name().unwrap())
            .exists(),
        "the refused acquisition must not have created a leaf in the junction target"
    );
    let _ = std::fs::remove_dir(&leaf);
    std::fs::remove_dir_all(&root).unwrap();
    std::fs::remove_dir_all(&target_root).unwrap();
}

/// **Invert-verified**: removing the final-path comparison from
/// `validate_leaf` makes this exact test start passing - the junction would
/// resolve transparently and never be caught.
#[test]
fn a_leaf_junction_is_refused() {
    let root = scratch_root("junction");
    let real_target = root.join("real-target");
    std::fs::create_dir(&real_target).unwrap();
    create_junction(&leaf_path(&root), &real_target);

    let error =
        directory::ensure_private(&root).expect_err("a leaf reached through a junction is refused");
    assert_eq!(error.code, agent_desktop_core::ErrorCode::Internal);
    assert_eq!(
        error.details.as_ref().unwrap()["kind"],
        "lease_directory_untrusted"
    );
    std::fs::remove_dir_all(&real_target).unwrap();
    let _ = std::fs::remove_dir(leaf_path(&root));
    std::fs::remove_dir_all(&root).unwrap();
}

fn icacls(arguments: &[&str]) {
    let output = std::process::Command::new("icacls")
        .args(arguments)
        .output()
        .expect("icacls must spawn");
    assert!(
        output.status.success(),
        "icacls {arguments:?} failed: {}",
        String::from_utf8_lossy(&output.stdout)
    );
}

/// A leaf that another account owns and that gives this token only read
/// access cannot be opened for `WRITE_DAC`. Validation must still reach its
/// own verdict on it, so the refusal names the owner and the path instead of
/// surfacing a bare "Access is denied".
#[test]
fn a_leaf_that_denies_write_dac_is_refused_with_a_named_cause_and_the_path() {
    let root = scratch_root("owner-denies-write-dac");
    let leaf = private_leaf(&root);
    let token_user = format!(
        "*{}",
        sid::process_token_user_sid()
            .unwrap()
            .to_string_form()
            .unwrap()
    );
    let path = leaf.to_string_lossy().into_owned();
    icacls(&[
        &path,
        "/inheritance:r",
        "/grant:r",
        "*S-1-5-18:(OI)(CI)F",
        &format!("{token_user}:(OI)(CI)RX"),
    ]);
    icacls(&[&path, "/setowner", "*S-1-5-18"]);

    let error = directory::ensure_private(&root).expect_err("a SYSTEM-owned leaf is refused");

    assert!(
        error.message.contains("owner"),
        "the refusal must name the owner, not a bare access error: {}",
        error.message
    );
    assert!(
        !error.message.contains("Access is denied"),
        "{}",
        error.message
    );
    let details = error.details.as_ref().unwrap();
    assert_eq!(details["kind"], "lease_directory_untrusted");
    assert_eq!(details["path"], path);
    assert_eq!(
        error.disposition,
        agent_desktop_core::DeliverySemantics::not_delivered()
    );
    icacls(&[&path, "/setowner", &token_user]);
    icacls(&[&path, "/grant", &format!("{token_user}:(OI)(CI)F")]);
    std::fs::remove_dir_all(&root).ok();
}
