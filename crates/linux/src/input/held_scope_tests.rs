use std::ffi::OsString;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use agent_desktop_core::{DeliverySemantics, ErrorCode};

use super::{HeldScope, recordable_with, runtime_root_in};
use crate::input::held_journal::HeldJournal;

fn directory(name: &str, mode: u32) -> PathBuf {
    let dir =
        crate::system::test_support::scratch_dir::ScratchDir::new(&format!("ad-scope-{name}"))
            .into_path();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).expect("the mode");
    dir
}

fn named(dir: &std::path::Path) -> Option<OsString> {
    Some(dir.as_os_str().to_owned())
}

#[test]
fn a_runtime_directory_only_this_user_can_enter_holds_the_journal() {
    let dir = directory("private", 0o700);
    assert_eq!(
        runtime_root_in(named(&dir)),
        Some(dir.join("agent-desktop-input"))
    );
}

#[test]
fn a_runtime_directory_other_users_can_enter_holds_no_journal() {
    for (name, mode) in [("open", 0o777), ("group", 0o750), ("other", 0o701)] {
        let dir = directory(name, mode);
        assert_eq!(runtime_root_in(named(&dir)), None, "mode {mode:o}");
    }
    assert_eq!(runtime_root_in(None), None);
    assert_eq!(runtime_root_in(Some(OsString::new())), None);
}

#[test]
fn a_symlink_to_a_private_directory_holds_no_journal() {
    let target = directory("link-target", 0o700);
    let link = target.with_file_name(format!("ad-scope-link-{}", std::process::id()));
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(&target, &link).expect("the symlink");
    assert_eq!(runtime_root_in(named(&link)), None);
}

#[test]
fn a_private_directory_of_another_user_holds_no_journal() {
    let foreign = std::path::Path::new("/root");
    let euid = rustix::process::geteuid().as_raw();
    let Ok(metadata) = std::fs::metadata(foreign) else {
        return;
    };
    if metadata.uid() == euid || metadata.mode() & 0o077 != 0 {
        return;
    }
    assert_eq!(runtime_root_in(named(foreign)), None);
}

#[test]
fn input_in_a_session_whose_runtime_directory_is_shared_is_refused_before_any_edge() {
    let shared = directory("shared", 0o777);
    let error = HeldJournal::open(
        runtime_root_in(named(&shared)).as_deref(),
        HeldScope::x11(":7", "peer"),
    )
    .expect_err("a shared runtime directory cannot hold the journal");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert!(error.message.contains("private runtime directory"));
    let details = error.details.expect("details");
    assert_eq!(details["cause"], "held_input_unrecorded");
    assert_eq!(details["physical_delivery_started"], false);
    assert!(!shared.join("agent-desktop-input").exists());
}

#[test]
fn input_is_recordable_only_with_a_runtime_directory_an_own_instance_and_a_local_display() {
    let roots = [None, Some(Path::new("/run/user/1000/agent-desktop-input"))];
    let instances = [None, Some(""), Some("boot:100")];
    let displays = [
        (None, true),
        (Some(":0"), true),
        (Some(":1.0"), true),
        (Some("unix:2"), true),
        (Some("remote:0"), false),
        (Some("localhost:10.0"), false),
        (Some("not-a-display"), false),
    ];
    for root in roots {
        for instance in instances {
            for (display, local) in displays {
                let recordable = root.is_some() && instance.is_some_and(|i| !i.is_empty()) && local;
                let outcome = recordable_with(root, instance, display);
                assert_eq!(
                    outcome.is_ok(),
                    recordable,
                    "{root:?} {instance:?} {display:?}"
                );
                if let Err(error) = outcome {
                    let details = error.details.as_ref().expect("details");
                    assert_eq!(details["cause"], "held_input_unrecorded");
                    assert_eq!(
                        error.disposition,
                        agent_desktop_core::DeliverySemantics::not_delivered()
                    );
                }
            }
        }
    }
}
