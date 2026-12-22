use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;

use crate::system::interaction::home_walk::{LOCK_DIR_NAME, link_parts};
use crate::system::test_support::scratch_dir::ScratchDir;

use super::*;

fn no_passwd_home(_uid: u32) -> Result<PathBuf, String> {
    Err("the passwd database was not consulted".to_owned())
}

fn resolved_path(selected: LockRoot) -> PathBuf {
    match selected {
        LockRoot::UserRuntime(path) => path,
        LockRoot::UserHome(root) => root.path,
        other => panic!("expected a usable lock root, got {other:?}"),
    }
}

fn missing_session(selected: LockRoot) -> PathBuf {
    match selected {
        LockRoot::MissingSession(path) => path,
        other => panic!("expected a missing session, got {other:?}"),
    }
}

fn invalidation(selected: LockRoot) -> String {
    match selected {
        LockRoot::InvalidRuntime(detail) => detail,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn home_state(seats: &Path, run_user: &Path, uid: u32, home: Result<PathBuf, String>) -> LockRoot {
    resolve_lock_root(seats, run_user, uid, |_| home)
}

fn reown(path: &Path, owner: u32) {
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    assert_eq!(
        unsafe { libc::lchown(name.as_ptr(), owner, u32::MAX) },
        0,
        "lchown {}",
        path.display()
    );
}

#[test]
fn an_inherited_descriptor_must_be_a_nonnegative_integer() {
    assert_eq!(parse_fd("7").expect("a plain descriptor parses"), 7);
    for bad in ["-1", "x", ""] {
        let error = parse_fd(bad).expect_err("a malformed descriptor must be refused");
        assert_eq!(error.code, ErrorCode::InvalidArgs);
    }
}

#[test]
fn the_lock_root_prefers_the_private_user_runtime_directory() {
    let uid = unsafe { libc::geteuid() };
    let scratch = ScratchDir::new("linux-lock-root");
    let seats = scratch.join("seats");
    let run_user = scratch.join("run-user");
    let session = run_user.join(uid.to_string());
    let resolve = || resolve_lock_root(&seats, &run_user, uid, no_passwd_home);
    std::fs::create_dir(&run_user).unwrap();

    std::fs::create_dir(&seats).unwrap();
    assert_eq!(missing_session(resolve()), session);

    std::fs::create_dir(&session).unwrap();
    std::fs::set_permissions(&session, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(resolve(), LockRoot::InvalidRuntime(_)));

    std::fs::set_permissions(&session, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(resolved_path(resolve()), session);

    std::fs::remove_dir(&seats).unwrap();
    assert_eq!(resolved_path(resolve()), session);

    std::fs::write(&seats, b"").unwrap();
    assert_eq!(resolved_path(resolve()), session);

    std::fs::remove_dir(&session).unwrap();
    std::os::unix::fs::symlink(&run_user, &session).unwrap();
    assert!(matches!(resolve(), LockRoot::InvalidRuntime(_)));

    std::fs::remove_file(&session).unwrap();
    assert!(matches!(resolve(), LockRoot::InvalidRuntime(_)));
}

#[test]
fn a_host_without_logind_locks_in_the_passwd_home() {
    let uid = unsafe { libc::geteuid() };
    let scratch = ScratchDir::new("linux-home-lock-root");
    let seats = scratch.join("seats");
    let run_user = scratch.join("run-user");
    let home = scratch.join("home");
    std::fs::create_dir(&run_user).unwrap();
    std::fs::create_dir(&home).unwrap();
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o755)).unwrap();
    let expected = home.join(LOCK_DIR_NAME);
    let resolve = || {
        resolve_lock_root(&seats, &run_user, uid, |_| {
            Ok::<PathBuf, String>(home.clone())
        })
    };

    assert_eq!(resolved_path(resolve()), expected);
    assert_eq!(expected.parent(), Some(home.as_path()));
    let created = std::fs::symlink_metadata(&expected).expect("the lock root is created");
    assert!(created.is_dir());
    assert_eq!(created.uid(), uid);
    assert_eq!(created.permissions().mode() & 0o077, 0);

    std::fs::set_permissions(&expected, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(resolved_path(resolve()), expected);
    assert_eq!(
        std::fs::symlink_metadata(&expected)
            .unwrap()
            .permissions()
            .mode()
            & 0o077,
        0
    );
}

#[test]
fn a_search_only_ancestor_is_traversed() {
    let uid = unsafe { libc::geteuid() };
    let scratch = ScratchDir::new("linux-home-0711");
    let seats = scratch.join("seats");
    let run_user = scratch.join("run-user");
    let gate = scratch.join("gate");
    std::fs::create_dir(&run_user).unwrap();
    std::fs::create_dir_all(gate.join("home")).unwrap();
    std::fs::set_permissions(&gate, std::fs::Permissions::from_mode(0o711)).unwrap();
    reown(&gate, 0);

    assert_eq!(
        resolved_path(home_state(&seats, &run_user, uid, Ok(gate.join("home")))),
        gate.join("home").join(LOCK_DIR_NAME)
    );
}

#[test]
fn the_passwd_fallback_refuses_anything_it_cannot_anchor() {
    let uid = unsafe { libc::geteuid() };
    let scratch = ScratchDir::new("linux-home-refused");
    let seats = scratch.join("seats");
    let run_user = scratch.join("run-user");
    let home = scratch.join("home");
    let parent = scratch.join("parent");
    std::fs::create_dir(&run_user).unwrap();
    std::fs::create_dir(&home).unwrap();
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::create_dir(&parent).unwrap();
    std::fs::create_dir(parent.join("home")).unwrap();
    let state = |home: Result<PathBuf, String>| home_state(&seats, &run_user, uid, home);

    let relative = invalidation(state(Ok(PathBuf::from("relative/home"))));
    assert!(relative.contains("absolute"), "{relative}");
    let dotdot = invalidation(state(Ok(PathBuf::from("/tmp/../etc"))));
    assert!(dotdot.contains("absolute"), "{dotdot}");
    let missing = invalidation(state(Err("no passwd entry for uid".to_owned())));
    assert!(missing.contains("no passwd entry"), "{missing}");
    let absent = invalidation(state(Ok(scratch.join("absent"))));
    assert!(absent.contains("inspect"), "{absent}");
    let foreign = invalidation(home_state(
        &seats,
        &run_user,
        uid.wrapping_add(1),
        Ok(home.clone()),
    ));
    assert!(foreign.contains("owned by uid"), "{foreign}");

    for mode in [0o770, 0o707, 0o777] {
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(mode)).unwrap();
        let writable = invalidation(state(Ok(home.clone())));
        assert!(writable.contains("writable"), "{mode:o}: {writable}");
    }
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o750)).unwrap();
    assert_eq!(
        resolved_path(state(Ok(home.clone()))),
        home.join(LOCK_DIR_NAME)
    );

    let link = scratch.join("home-link");
    std::os::unix::fs::symlink(&home, &link).unwrap();
    let linked = invalidation(state(Ok(link)));
    assert!(linked.contains("symlink"), "{linked}");

    let stranger = if uid == 0 { 65_534 } else { uid };
    let parent_link = scratch.join("parent-link");
    std::os::unix::fs::symlink(&parent, &parent_link).unwrap();
    reown(&parent_link, stranger);
    let hop = invalidation(home_state(
        &seats,
        &run_user,
        stranger,
        Ok(parent_link.join("home")),
    ));
    assert!(hop.contains("symlink") && hop.contains("root"), "{hop}");

    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o777)).unwrap();
    let ancestor = invalidation(state(Ok(parent.join("home"))));
    assert!(
        ancestor.contains("ancestor") && ancestor.contains("writable"),
        "{ancestor}"
    );

    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o1777)).unwrap();
    reown(&parent, stranger);
    let sticky = invalidation(home_state(
        &seats,
        &run_user,
        stranger,
        Ok(parent.join("home")),
    ));
    assert!(
        sticky.contains("ancestor") && sticky.contains("writable"),
        "{sticky}"
    );

    reown(&parent, uid);
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        resolved_path(state(Ok(parent.join("home")))),
        parent.join("home").join(LOCK_DIR_NAME)
    );

    let root = home.join(LOCK_DIR_NAME);
    std::fs::remove_dir(&root).unwrap();
    std::os::unix::fs::symlink(&home, &root).unwrap();
    let lock_link = invalidation(state(Ok(home.clone())));
    assert!(lock_link.contains("Lock root"), "{lock_link}");
    std::fs::remove_file(&root).unwrap();
    std::fs::write(&root, b"").unwrap();
    let lock_file = invalidation(state(Ok(home.clone())));
    assert!(lock_file.contains("Lock root"), "{lock_file}");
}

#[test]
fn a_guest_locks_in_its_own_private_runtime_dir_and_never_the_host_root() {
    let uid = unsafe { libc::geteuid() };
    let scratch = ScratchDir::new("linux-guest-lock-root");
    let seats = scratch.join("seats");
    let run_user = scratch.join("run-user");
    std::fs::create_dir_all(run_user.join(uid.to_string())).expect("host root");
    std::fs::set_permissions(
        run_user.join(uid.to_string()),
        std::fs::Permissions::from_mode(0o700),
    )
    .expect("private host root");
    let guest = scratch.join("guest-private");
    std::fs::create_dir(&guest).expect("guest runtime");
    std::fs::set_permissions(&guest, std::fs::Permissions::from_mode(0o700)).expect("private");
    let open = scratch.join("guest-open");
    std::fs::create_dir(&open).expect("open runtime");
    std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o750)).expect("open");
    let missing = scratch.join("guest-missing");
    let select = |guest_flag: bool, runtime: Option<&Path>| {
        select_lock_root(guest_flag, runtime, &seats, &run_user, uid, no_passwd_home)
    };
    assert_eq!(resolved_path(select(true, Some(&guest))), guest);
    assert!(matches!(
        select(true, Some(&open)),
        LockRoot::InvalidRuntime(_)
    ));
    assert!(matches!(
        select(true, Some(&missing)),
        LockRoot::InvalidRuntime(_)
    ));
    assert!(matches!(select(true, None), LockRoot::InvalidRuntime(_)));
    for runtime in [Some(guest.as_path()), Some(open.as_path()), None] {
        assert_eq!(
            resolved_path(select(false, runtime)),
            run_user.join(uid.to_string())
        );
    }
}

#[test]
fn a_symlink_target_may_not_climb_with_parent_directories() {
    let site = Path::new("/home/user/link");
    assert!(link_parts(Path::new("../etc"), site).is_err());
    assert!(link_parts(Path::new("a/../b"), site).is_err());
    let (parts, absolute) = link_parts(Path::new("/run/./x"), site).expect("a clean target parses");
    assert!(absolute);
    assert_eq!(parts.len(), 2);
}

#[test]
fn the_passwd_buffer_grows_until_the_entry_fits() {
    let uid = unsafe { libc::geteuid() };
    let expected = passwd_home(uid).expect("the effective user has a passwd home");
    let grown = passwd_home_with(uid, 1).expect("the buffer grows until the entry fits");
    assert_eq!(grown, expected);
    assert!(expected.is_absolute());
}
