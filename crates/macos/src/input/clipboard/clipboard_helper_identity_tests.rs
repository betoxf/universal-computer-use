use super::super::clipboard_helper_acl::{ACL_TYPE_EXTENDED, Acl, acl_free};
use super::*;
use std::ffi::c_int;
use std::os::unix::fs::PermissionsExt;

#[test]
fn helper_identity_rejects_replaced_ancestor_after_discovery() {
    let root = fixture_root();
    let bin = root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let helper = bin.join(protocol::HELPER_BASENAME);
    create_helper(&helper);
    let identity = HelperIdentity::read(helper).unwrap();

    std::fs::rename(&bin, root.join("old-bin")).unwrap();
    std::fs::create_dir(&bin).unwrap();
    let replacement = bin.join(protocol::HELPER_BASENAME);
    create_helper(&replacement);

    assert!(identity.revalidate().is_err());
    std::fs::remove_file(replacement).unwrap();
    std::fs::remove_dir(bin).unwrap();
    let old_bin = root.join("old-bin");
    std::fs::remove_file(old_bin.join(protocol::HELPER_BASENAME)).unwrap();
    std::fs::remove_dir(old_bin).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn helper_identity_rejects_acl_write_access_on_ancestor() {
    let root = fixture_root();
    let bin = root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    set_acl(
        &bin,
        "!#acl 1\ngroup:ABCDEFAB-CDEF-ABCD-EFAB-CDEF0000000C:everyone:12:allow:write,delete_child\n",
    );
    let helper = bin.join(protocol::HELPER_BASENAME);
    create_helper(&helper);

    assert!(HelperIdentity::read(helper.clone()).is_err());
    std::fs::remove_file(helper).unwrap();
    std::fs::remove_dir(bin).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn helper_identity_rejects_acl_write_access_on_helper() {
    let root = fixture_root();
    let bin = root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let helper = bin.join(protocol::HELPER_BASENAME);
    create_helper(&helper);
    set_acl(
        &helper,
        "!#acl 1\ngroup:ABCDEFAB-CDEF-ABCD-EFAB-CDEF0000000C:everyone:12:allow:write\n",
    );

    assert!(HelperIdentity::read(helper.clone()).is_err());
    std::fs::remove_file(helper).unwrap();
    std::fs::remove_dir(bin).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn a_fifo_in_place_of_the_helper_is_rejected_without_blocking() {
    let root = fixture_root();
    let helper = root.join(protocol::HELPER_BASENAME);
    create_helper(&helper);
    let identity = HelperIdentity::read(helper.clone()).unwrap();

    std::fs::remove_file(&helper).unwrap();
    make_fifo(&helper);

    assert_helper_invalid(&identity.revalidate().unwrap_err());
    assert_helper_invalid(&open_on_background(identity));

    std::fs::remove_file(helper).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn open_verified_rejects_a_fifo_whose_recorded_identity_matches() {
    use std::os::unix::fs::MetadataExt;
    let root = fixture_root();
    let helper = root.join(protocol::HELPER_BASENAME);
    make_fifo(&helper);
    let metadata = std::fs::symlink_metadata(&helper).unwrap();
    let identity = HelperIdentity {
        path: helper.clone(),
        device: metadata.dev(),
        inode: metadata.ino(),
        owner: metadata.uid(),
        mode: metadata.mode(),
        links: metadata.nlink(),
        ancestors: Vec::new(),
    };

    assert_helper_invalid(&open_on_background(identity));

    std::fs::remove_file(helper).unwrap();
    std::fs::remove_dir(root).unwrap();
}

fn make_fifo(path: &std::path::Path) {
    let native = CString::new(path.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(native.as_ptr(), 0o700) }, 0);
}

fn open_on_background(identity: HelperIdentity) -> AdapterError {
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || send.send(identity.open_verified()).unwrap());
    receive
        .recv_timeout(std::time::Duration::from_secs(2))
        .expect("opening a substituted helper must not block waiting for a writer")
        .expect_err("a FIFO is never a valid clipboard helper")
}

fn assert_helper_invalid(error: &AdapterError) {
    assert_eq!(error.code, ErrorCode::ActionNotSupported);
    let kind = error
        .details
        .as_ref()
        .and_then(|details| details.get("kind"))
        .and_then(serde_json::Value::as_str);
    assert_eq!(kind, Some("clipboard_helper_invalid"), "{}", error.message);
}

fn fixture_root() -> std::path::PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let root = std::env::temp_dir().join(format!(
        "clipboard-helper-identity-{}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&root).unwrap();
    root
}

fn create_helper(path: &std::path::Path) {
    std::fs::write(path, b"controlled helper fixture").unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
}

fn set_acl(path: &std::path::Path, text: &str) {
    unsafe extern "C" {
        fn acl_from_text(text: *const std::ffi::c_char) -> Acl;
        fn acl_set_file(path: *const std::ffi::c_char, kind: c_int, acl: Acl) -> c_int;
    }
    let path = CString::new(path.as_os_str().as_bytes()).unwrap();
    let text = CString::new(text).unwrap();
    let acl = unsafe { acl_from_text(text.as_ptr()) };
    assert!(
        !acl.is_null(),
        "acl_from_text failed: {}",
        std::io::Error::last_os_error()
    );
    assert_eq!(
        unsafe { acl_set_file(path.as_ptr(), ACL_TYPE_EXTENDED, acl) },
        0
    );
    unsafe { acl_free(acl) };
}

#[test]
fn helper_identity_accepts_current_user_acl_on_helper_and_ancestor() {
    let root = fixture_root();
    let helper = root.join(protocol::HELPER_BASENAME);
    create_helper(&helper);
    let username = std::process::Command::new("id")
        .arg("-un")
        .output()
        .unwrap();
    assert!(username.status.success());
    let username = String::from_utf8(username.stdout).unwrap();
    for path in [&root, &helper] {
        let status = std::process::Command::new("chmod")
            .args([
                "+a",
                &format!(
                    "user:{} allow write,append,writeattr,writeextattr,writesecurity",
                    username.trim()
                ),
            ])
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success());
    }
    let identity = HelperIdentity::read(helper.clone()).unwrap();
    identity.revalidate().unwrap();
    std::fs::remove_file(helper).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn colocated_helper_resolves_a_symlinked_executable_to_its_real_directory() {
    let root = fixture_root().canonicalize().unwrap();
    let cellar = root.join("Cellar");
    let prefix_bin = root.join("bin");
    std::fs::create_dir(&cellar).unwrap();
    std::fs::create_dir(&prefix_bin).unwrap();
    let real_binary = cellar.join("agent-desktop");
    std::fs::write(&real_binary, b"cli").unwrap();
    std::os::unix::fs::symlink(&real_binary, prefix_bin.join("agent-desktop")).unwrap();

    assert_eq!(
        colocated_helper(&prefix_bin.join("agent-desktop")),
        Some(cellar.join(protocol::HELPER_BASENAME))
    );
    assert_eq!(
        colocated_helper(&cellar.join("missing")),
        Some(cellar.join(protocol::HELPER_BASENAME))
    );
    std::fs::remove_file(prefix_bin.join("agent-desktop")).unwrap();
    std::fs::remove_file(real_binary).unwrap();
    std::fs::remove_dir(prefix_bin).unwrap();
    std::fs::remove_dir(cellar).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn helper_identity_accepts_an_admin_group_writable_ancestor_and_rejects_a_staff_group_one() {
    use std::os::unix::fs::MetadataExt;
    let root = fixture_root();
    let prefix = root.join("prefix");
    std::fs::create_dir(&prefix).unwrap();
    std::fs::set_permissions(&prefix, std::fs::Permissions::from_mode(0o775)).unwrap();
    let helper = prefix.join(protocol::HELPER_BASENAME);
    create_helper(&helper);
    let inherited_group = std::fs::metadata(&prefix).unwrap().gid();
    if inherited_group != 80 {
        assert!(
            HelperIdentity::read(helper.clone()).is_err(),
            "a group-writable directory of group {inherited_group} must not be trusted"
        );
    }
    std::os::unix::fs::chown(&prefix, None, Some(80))
        .expect("this test needs the account to be in group admin (macOS dev accounts and GitHub macOS runners are)");
    HelperIdentity::read(helper.clone()).unwrap();
    std::fs::remove_file(helper).unwrap();
    std::fs::remove_dir(prefix).unwrap();
    std::fs::remove_dir(root).unwrap();
}

const USER: u32 = 501;
const OTHER_USER: u32 = 502;
const STAFF: u32 = 20;

#[test]
fn every_owner_group_and_mode_matches_the_trust_rule() {
    let mut trusted = 0_u32;
    for owner in [0, USER, OTHER_USER] {
        for group in [0, STAFF, ADMIN_GROUP] {
            for mode in 0..=0o7777_u32 {
                let verdict = is_trusted_directory(owner, group, mode, USER);
                let sticky = mode & 0o1000 != 0;
                let world = mode & 0o002 != 0;
                let group_write = mode & 0o020 != 0;
                if owner == OTHER_USER {
                    assert!(
                        !verdict,
                        "another user's directory is never trusted: {mode:o}"
                    );
                }
                if world && !sticky {
                    assert!(
                        !verdict,
                        "world-writable without sticky is never trusted: {mode:o}"
                    );
                }
                if group_write && !sticky && group != ADMIN_GROUP {
                    assert!(!verdict, "group {group} write is not trusted: {mode:o}");
                }
                let untrusted_world = world && !sticky;
                let untrusted_group = group_write && !sticky && group != ADMIN_GROUP;
                if owner != OTHER_USER && !untrusted_world && !untrusted_group {
                    assert!(
                        verdict,
                        "owner {owner} group {group} mode {mode:o} must be trusted"
                    );
                }
                trusted += u32::from(verdict);
            }
        }
    }
    assert!(trusted > 0);
}

#[test]
fn a_homebrew_cellar_is_trusted_and_a_staff_group_directory_is_not() {
    assert!(is_trusted_directory(USER, ADMIN_GROUP, 0o40775, USER));
    assert!(!is_trusted_directory(USER, STAFF, 0o40775, USER));
    assert!(!is_trusted_directory(USER, ADMIN_GROUP, 0o40777, USER));
    assert!(is_trusted_directory(0, 0, 0o41777, USER));
}
