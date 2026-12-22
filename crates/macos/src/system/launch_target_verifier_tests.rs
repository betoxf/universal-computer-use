//! The identity proof an addressed launch runs before it sends anything.

use super::*;
use std::os::unix::fs::PermissionsExt;

fn own_pid() -> i32 {
    i32::try_from(std::process::id()).expect("the test process id fits a pid_t")
}

fn own_instance() -> String {
    process_identity::token_for_pid(own_pid())
        .expect("the test process identity reads")
        .expect("the test process has an identity")
}

fn proof(bundle_id: &str) -> TargetVerifier {
    TargetVerifier {
        instance: own_instance(),
        expected_bundle_id: Some(bundle_id.to_owned()),
    }
}

fn fixture(name: &str) -> (PathBuf, PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!(
        "launch-proof-{}-{}-{name}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let bundle = root.join(name);
    let executables = bundle.join("Contents").join("MacOS");
    std::fs::create_dir_all(&executables).unwrap();
    let executable = executables.join(name);
    std::fs::write(&executable, b"fixture").unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    (root, bundle, executable)
}

#[test]
fn a_generation_that_is_not_the_one_addressed_is_refused() {
    const ABSENT_PID: i32 = 999_999_999;
    let earlier = TargetVerifier {
        instance: "macos-proc-v1:1:1".into(),
        expected_bundle_id: None,
    };

    assert_eq!(
        earlier.check(own_pid(), std::ptr::null(), std::ptr::null()),
        INSTANCE_CHANGED
    );
    assert_eq!(
        proof("com.example.fixture").check(ABSENT_PID, std::ptr::null(), std::ptr::null()),
        INSTANCE_CHANGED
    );
}

#[test]
fn only_the_addressed_bundle_identifier_is_accepted() {
    let (root, bundle, _) = fixture("fixture");
    let bundle_path = std::ffi::CString::new(bundle.to_string_lossy().as_bytes()).unwrap();
    let advertised = std::ffi::CString::new("COM.EXAMPLE.FIXTURE").unwrap();
    let check = |bundle_id: &str| {
        proof(bundle_id).check(own_pid(), bundle_path.as_ptr(), advertised.as_ptr())
    };

    assert_eq!(
        check("com.example.fixture"),
        EXECUTABLE_OUTSIDE_BUNDLE,
        "the mixed-case identifier was accepted, so the proof reached the bundle check"
    );
    assert_eq!(check("com.example.other"), BUNDLE_ID_MISMATCH);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn an_executable_belongs_only_to_the_bundle_that_contains_it() {
    let (root, bundle, executable) = fixture("fixture");
    let (_, neighbour, _) = fixture("neighbour");

    assert!(executable_is_inside(&executable, &bundle));
    assert!(!executable_is_inside(&executable, &neighbour));
    assert!(!executable_is_inside(&executable, &executable));
    assert!(!executable_is_inside(&executable, &root.join("absent")));
    std::fs::remove_dir_all(root).unwrap();
    std::fs::remove_dir_all(neighbour).unwrap();
}
