//! The creation instant is the security boundary these tests measure: the
//! observer reads the object at the first instruction after the kernel created
//! it, before the creation call has even returned, which is the only point that
//! can tell a DACL applied at creation from one added afterwards.

use super::Scratch;
use crate::system::private_directory::{self, dacl_is_protected, with_create_observer};
use crate::system::private_file::WindowsPrivateFile;
use crate::system::private_file::dacl;
use crate::system::private_file::path::{DIRECTORY_PIN_ACCESS, open_directory_no_follow};
use agent_desktop_core::PrivateFileOps;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use windows_sys::Win32::Foundation::GENERIC_WRITE;
use windows_sys::Win32::Storage::FileSystem::{
    CREATE_NEW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    READ_CONTROL,
};

#[derive(Debug)]
struct Observed {
    path: PathBuf,
    is_directory: bool,
    private: bool,
    protected: bool,
}

fn observe_creation(run: impl FnOnce()) -> Vec<Observed> {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&seen);
    with_create_observer(
        move |path| {
            let handle = open_directory_no_follow(path, DIRECTORY_PIN_ACCESS | READ_CONTROL).ok();
            let private = handle
                .as_ref()
                .is_some_and(|handle| dacl::require_protected_private(handle).is_ok());
            let protected = handle
                .as_ref()
                .and_then(|handle| dacl_is_protected(handle).ok())
                .unwrap_or(false);
            record.borrow_mut().push(Observed {
                path: path.to_path_buf(),
                is_directory: path.is_dir(),
                private,
                protected,
            });
        },
        run,
    );
    Rc::try_unwrap(seen)
        .expect("the observer must be released by the time the run returns")
        .into_inner()
}

fn assert_created_private(observed: &Observed) {
    assert!(
        observed.private,
        "{} must be created with the private DACL",
        observed.path.display()
    );
    assert!(
        observed.protected,
        "{} must be created with a DACL already protected from inherited ACEs",
        observed.path.display()
    );
}

/// **Invert-verified**: with `std::fs::create_dir` plus the old post-create
/// `SetSecurityInfo` every created component is protected by the time the
/// caller sees it, but only this instant shows it never had an unprotected
/// moment for another principal to open a handle in.
#[test]
fn every_created_component_is_private_and_protected_at_the_first_instant() {
    let root = Scratch::new("created-first-instant");
    let nested = root.path().join("sessions").join("s1").join("trace");

    let observed = observe_creation(|| {
        WindowsPrivateFile::new().ensure_private(&nested).unwrap();
    });

    assert_eq!(
        observed.len(),
        3,
        "the walk creates every missing component: {observed:?}"
    );
    for observation in &observed {
        assert!(
            observation.is_directory,
            "{} must be a directory",
            observation.path.display()
        );
        assert_created_private(observation);
    }
}

#[test]
fn a_created_lease_directory_and_its_temporary_file_are_both_protected() {
    let root = Scratch::new("created-lease-acl");

    let observed = observe_creation(|| {
        WindowsPrivateFile::new()
            .write_atomic(&root.path().join("artifact.json"), b"payload")
            .unwrap();
    });

    assert_eq!(
        observed.len(),
        2,
        "a lease directory and one temporary file must be created: {observed:?}"
    );
    assert!(
        observed[0].is_directory && !observed[1].is_directory,
        "the lease directory comes first: {observed:?}"
    );
    for observation in &observed {
        assert_created_private(observation);
    }
}

#[test]
fn creating_an_existing_directory_reports_not_created() {
    let root = Scratch::new("created-already-exists");
    let existing = root.path().join("existing");
    std::fs::create_dir(&existing).unwrap();
    let acl = dacl::directory_protected_acl().unwrap();

    assert!(
        !private_directory::create_protected(&existing, &acl).unwrap(),
        "an existing directory must be reported as not created"
    );
    assert!(
        private_directory::create_protected(&root.path().join("fresh"), &acl).unwrap(),
        "a new directory must be reported as created"
    );
}

/// **Invert-verified**: without `SE_DACL_PROTECTED` at creation, the
/// inheritable `BUILTIN\Users` ACE planted on the parent lands on both created
/// objects and `require_private` refuses them.
#[test]
fn a_created_object_under_an_inheritable_grant_stays_private() {
    let root = Scratch::new("created-widened-parent");
    let widened = root.path().join("widened");
    std::fs::create_dir(&widened).unwrap();
    grant_inheritable_users_read(&widened);

    let nested = widened.join("nested");
    private_directory::create_protected(&nested, &dacl::directory_protected_acl().unwrap())
        .unwrap();
    let directory = open_directory_no_follow(&nested, DIRECTORY_PIN_ACCESS | READ_CONTROL).unwrap();
    dacl::require_protected_private(&directory)
        .expect("an inheritable grant on the parent must not reach a created directory");

    let artifact = widened.join("artifact.json");
    let file = private_directory::create_protected_file(
        &artifact,
        GENERIC_WRITE,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        CREATE_NEW,
        FILE_ATTRIBUTE_NORMAL,
        &dacl::file_protected_acl().unwrap(),
    )
    .unwrap();
    dacl::require_protected_private(&file)
        .expect("an inheritable grant on the parent must not reach a created file");
}

#[test]
fn a_private_append_file_is_created_with_the_protected_dacl() {
    let root = Scratch::new("created-append-acl");
    let artifact = root.path().join("append.log");

    let file = WindowsPrivateFile::new()
        .open_private_append(&artifact)
        .unwrap();

    assert!(
        dacl_is_protected(&file).unwrap(),
        "an append target must be created protected, so no later inheritable grant reaches it"
    );
}

/// The walk creates `fresh`, which makes everything below it this tool's. The
/// next component wins the create race — it exists when the walk never made it
/// — so only the `entered_private_root` latch can be what gets it validated
/// instead of believed on its attributes.
#[test]
fn a_component_that_wins_the_creation_race_below_the_boundary_is_validated() {
    let root = Scratch::new("created-race");
    let raced = root.path().join("fresh").join("raced");
    let leaf = raced.join("leaf");

    let refused = crate::system::private_file::path::with_competing_creation(
        &raced,
        plant_with_a_foreign_principal,
        || WindowsPrivateFile::new().ensure_private(&leaf),
    )
    .expect_err("an intermediate the walk did not author must be validated");

    assert_eq!(refused.kind(), std::io::ErrorKind::PermissionDenied);
    assert!(
        refused.to_string().contains("untrusted principal"),
        "the refusal must name the foreign grant: {refused}"
    );
    assert!(
        !leaf.exists(),
        "the walk must refuse before it creates anything below the raced component"
    );
}

/// **Invert-verified**: promoting the append target instead of refusing it is
/// Finding #70. A retained handle on the parent grants itself read before the
/// promotion overwrites the DACL, and Windows does not revoke a handle it has
/// already granted, so every later append would be readable.
#[test]
fn an_inherited_private_append_target_is_refused_and_left_alone() {
    let root = Scratch::new("created-append-refused");
    let target = root.path().join("segment.jsonl");
    std::fs::write(&target, b"{}\n").expect("the legacy segment must write");

    let refused = WindowsPrivateFile::new()
        .open_private_append(&target)
        .expect_err("an append target that can still inherit must be refused");
    assert_eq!(refused.kind(), std::io::ErrorKind::PermissionDenied);

    let handle = std::fs::File::open(&target).unwrap();
    assert!(
        !dacl_is_protected(&handle).unwrap(),
        "the refused append target must not be re-authored in place"
    );
}

/// The upgrade half: what an earlier release left inheritance-enabled still
/// works, because none of it carries ongoing data. The boundary directory is
/// promoted, the lock file is promoted, and the destination is superseded by a
/// file created protected rather than the old object being re-authored.
#[test]
fn a_legacy_inherited_directory_destination_and_lock_are_upgraded() {
    let root = Scratch::new("created-legacy-upgrade");
    let directory = root.path().join("sessions");
    std::fs::create_dir(&directory).expect("the legacy directory must be creatable");
    let destination = directory.join("session.json");
    std::fs::write(&destination, b"{\"id\":\"s1\"}").expect("the legacy manifest must write");
    let lock = directory.join("session.lock");
    std::fs::write(&lock, b"").expect("the legacy lock must write");

    WindowsPrivateFile::new()
        .write_atomic(&destination, b"{\"id\":\"s2\"}")
        .expect("a legacy private destination must be superseded cleanly");
    let locked = WindowsPrivateFile::new()
        .open_private_lock(&lock, true)
        .expect("a legacy inherited lock file must be promoted");

    let boundary = open_directory_no_follow(&directory, DIRECTORY_PIN_ACCESS | READ_CONTROL)
        .expect("the boundary must be readable after the upgrade");
    dacl::require_protected_private(&boundary).expect("the directory boundary must end protected");
    let replaced = std::fs::File::open(&destination).unwrap();
    dacl::require_protected_private(&replaced).expect("the replaced file must be protected");
    dacl::require_protected_private(&locked).expect("the lock file must end protected");
    assert_eq!(
        WindowsPrivateFile::new()
            .read_private_bounded(&destination, 64)
            .unwrap(),
        b"{\"id\":\"s2\"}"
    );
}

/// **Invert-verified**: promoting on principals alone re-authors an object a
/// foreign principal already reaches, which is worse than refusing it.
#[test]
fn an_existing_object_with_a_foreign_principal_is_refused_and_never_promoted() {
    let root = Scratch::new("created-foreign-refused");
    let directory = root.path().join("guests");
    std::fs::create_dir(&directory).unwrap();
    icacls(&[&shown(&directory), "/grant", "*S-1-5-32-546:(OI)(CI)(R)"]);
    let append = root.path().join("guests.log");
    std::fs::write(&append, b"prior").unwrap();
    icacls(&[&shown(&append), "/grant", "*S-1-5-32-546:(R)"]);

    let refused = WindowsPrivateFile::new()
        .ensure_private(&directory)
        .expect_err("a directory granting BUILTIN\\Guests must be refused");
    assert_eq!(refused.kind(), std::io::ErrorKind::PermissionDenied);
    let refused = WindowsPrivateFile::new()
        .open_private_append(&append)
        .expect_err("an append file granting BUILTIN\\Guests must be refused");
    assert_eq!(refused.kind(), std::io::ErrorKind::PermissionDenied);

    let directory_handle =
        open_directory_no_follow(&directory, DIRECTORY_PIN_ACCESS | READ_CONTROL).unwrap();
    assert!(
        !dacl_is_protected(&directory_handle).unwrap(),
        "a refused directory must not be re-authored"
    );
    let file_handle = std::fs::File::open(&append).unwrap();
    assert!(
        !dacl_is_protected(&file_handle).unwrap(),
        "a refused append file must not be re-authored"
    );
}

fn plant_with_a_foreign_principal(path: &Path) {
    std::fs::create_dir(path).expect("the competing directory must be creatable");
    icacls(&[&shown(path), "/grant", "*S-1-5-32-546:(OI)(CI)(R)"]);
}

fn grant_inheritable_users_read(directory: &Path) {
    icacls(&[&shown(directory), "/grant", "*S-1-5-32-545:(OI)(CI)(R)"]);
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
