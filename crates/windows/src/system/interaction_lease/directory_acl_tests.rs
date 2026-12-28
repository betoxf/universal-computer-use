//! What the lease folder and the profile directory above it must prove: the
//! folder is protected from the first instant it exists, its name cannot be
//! swapped while a lease holds it, and the directory it lives in hands nobody
//! else the means to delete, create inside, or re-point it.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use agent_desktop_core::Deadline;
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, READ_CONTROL,
};

use super::{dacl, directory};
use crate::system::private_directory;
use crate::system::private_file::tests::create_junction;
use crate::system::test_support::helpers::with_interaction_lease_test_lock;

fn leaf_is_private(path: &Path) -> bool {
    let Ok(pin) = private_directory::pin_directory_no_follow(
        path,
        FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | READ_CONTROL,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
    ) else {
        return false;
    };
    dacl::with_dacl(&pin, dacl::require_leaf).is_ok()
}

/// **Invert-verified**: dropping `FILE_ADD_SUBDIRECTORY` and
/// `FILE_WRITE_ATTRIBUTES` from the foreign mask makes every one of these
/// parents pass - the first because `Users` could still create inside it, the
/// second because a write-attributes handle alone is enough to re-point it.
#[test]
fn a_parent_granting_users_add_subdirectory_or_write_attributes_is_refused_before_leaf_creation() {
    for (label, grant) in [
        ("add-subdirectory", "*S-1-5-32-545:(AD)"),
        ("write-attributes", "*S-1-5-32-545:(WA)"),
        ("full-control", "*S-1-5-32-545:(OI)(CI)(F)"),
    ] {
        let root = super::tests::scratch_root(label);
        icacls(&[&shown(&root), "/grant", grant]);

        let refused = directory::ensure_private(&root)
            .expect_err("a profile directory another account can mutate must be refused");
        assert_eq!(
            refused.details.as_ref().unwrap()["kind"],
            "lease_directory_untrusted",
            "{grant} must be refused"
        );
        assert!(
            !super::tests::leaf_path(&root).exists(),
            "{grant}: no lease folder may be created"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}

/// **Invert-verified**: opening the profile directory with data access makes
/// this fail with a sharing violation, because any account can hold it that way
/// with `share = 0` and refuse the next open.
#[test]
fn a_parent_held_without_read_sharing_cannot_block_the_lease() {
    with_interaction_lease_test_lock(|| {
        let root = super::tests::scratch_root("blocked-parent");
        let blocked = private_directory::pin_directory_no_follow(&root, FILE_LIST_DIRECTORY, 0)
            .expect("any account may hold the profile directory for data access");
        assert!(
            private_directory::pin_directory_no_follow(&root, FILE_LIST_DIRECTORY, FILE_SHARE_READ)
                .is_err(),
            "the holder must really refuse another data-access open"
        );

        directory::ensure_private(&root).expect("a metadata-only parent open must not be refused");

        drop(blocked);
        std::fs::remove_dir_all(&root).unwrap();
    });
}

/// The lease folder is created with its DACL applied by the creation call
/// itself, so the very first instant it exists is already the private,
/// protected shape.
#[test]
fn a_fresh_leaf_carries_its_protected_dacl_at_the_first_instant() {
    let root = super::tests::scratch_root("fresh-leaf");
    let leaf = super::tests::leaf_path(&root);
    let seen = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&seen);

    private_directory::with_create_observer(
        move |created| {
            if created == leaf.as_path() {
                record.borrow_mut().push(leaf_is_private(created));
            }
        },
        || directory::ensure_private(&root).unwrap(),
    );

    let observed = seen.borrow().clone();
    assert_eq!(
        observed.len(),
        1,
        "the lease folder must be observed the instant it is created"
    );
    assert!(
        observed[0],
        "the lease folder must already carry its protected three-principal DACL"
    );
    drop(observed);
    std::fs::remove_dir_all(&root).unwrap();
}

/// **Invert-verified**: accepting an unprotected DACL lets a folder another
/// account created stand in for the lease, which is the shape the inherited
/// `C:\ProgramData` ACE produced.
#[test]
fn an_unprotected_leaf_is_refused() {
    let root = super::tests::scratch_root("unprotected-leaf");
    let leaf = super::tests::leaf_path(&root);
    std::fs::create_dir(&leaf).expect("the plain folder must be creatable");

    let refused = directory::ensure_private(&root)
        .expect_err("a lease folder without a protected DACL must be refused");
    assert_eq!(
        refused.details.as_ref().unwrap()["kind"],
        "lease_directory_untrusted"
    );
    std::fs::remove_dir_all(&root).unwrap();
}

/// The pin is the window-closer: while a lease lives the folder cannot be
/// renamed at all, and once it is released a swap is caught by validation before
/// any lock is taken.
#[test]
fn a_pinned_leaf_cannot_be_renamed_and_a_swapped_leaf_is_refused() {
    with_interaction_lease_test_lock(|| {
        let root = super::tests::scratch_root("pinned-leaf");
        let leaf = super::tests::leaf_path(&root);
        let aside = root.join("aside");
        let pinned = directory::ensure_private(&root).unwrap();

        let blocked =
            std::fs::rename(&leaf, &aside).expect_err("a pinned folder must not be renamable");
        let code = blocked.raw_os_error();
        assert!(
            code == Some(ERROR_SHARING_VIOLATION as i32)
                || code == Some(ERROR_ACCESS_DENIED as i32),
            "the blocked rename must report a sharing or access violation, got {code:?}"
        );

        drop(pinned);
        std::fs::rename(&leaf, &aside).expect("with the pin released the rename must succeed");

        let target = super::tests::scratch_root("swapped-leaf-target");
        create_junction(&leaf, &target);
        let refused = match super::acquire_at(&root, Deadline::after(500).unwrap()) {
            Ok(_) => panic!("a folder swapped for a junction must be refused"),
            Err(error) => error,
        };
        assert_eq!(
            refused.details.as_ref().unwrap()["kind"],
            "lease_directory_untrusted"
        );
        let _ = std::fs::remove_dir(leaf);
        std::fs::remove_dir_all(&root).unwrap();
        std::fs::remove_dir_all(&target).unwrap();
    });
}

fn icacls(arguments: &[&str]) {
    let status = std::process::Command::new("icacls")
        .args(arguments)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("icacls must spawn");
    assert!(status.success(), "icacls {arguments:?} must succeed");
}

fn shown(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}
