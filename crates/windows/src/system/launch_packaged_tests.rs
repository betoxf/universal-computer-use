use std::collections::HashSet;

use super::*;

#[test]
fn a_packaged_application_id_is_activated_in_both_forms() {
    let id = "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App";
    assert_eq!(launch_target(id), LaunchTarget::Packaged(id));
    assert_eq!(
        launch_target(&format!("shell:AppsFolder\\{id}")),
        LaunchTarget::Packaged(id)
    );
    assert_eq!(
        launch_target(&format!("SHELL:APPSFOLDER\\{id}")),
        LaunchTarget::Packaged(id)
    );
}

#[test]
fn a_classic_shell_entry_is_refused_before_activation() {
    let classic = "{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\notepad.exe";
    let target = format!("shell:AppsFolder\\{classic}");

    assert_eq!(launch_target(&target), LaunchTarget::ShellEntry);

    let error = shell_entry_refusal(&target);
    assert_eq!(error.code, ErrorCode::InvalidArgs);
    assert!(
        error
            .suggestion
            .unwrap_or_default()
            .contains("Get-StartApps"),
        "the refusal must name the id form activation accepts"
    );
}

#[test]
fn paths_and_program_names_are_never_packaged_applications() {
    for target in [
        "notepad",
        "notepad.exe",
        "C:\\Windows\\notepad.exe",
        "\\\\host\\share\\app.exe",
        "app!x.exe",
        "name_family!",
        "!App",
        "name!App",
        "a_b!c!d",
        "a_b!c d",
        "{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\notepad.exe",
        "",
    ] {
        assert_eq!(launch_target(target), LaunchTarget::Path, "{target:?}");
    }
}

#[test]
fn an_unsound_shell_form_is_left_to_the_path_launch() {
    for target in [
        "shell:AppsFolder\\",
        "shell:AppsFolder\\..\\x",
        "shell:AppsFolder\\a/b",
        "shell:AppsFolder\\a\u{0}b",
    ] {
        assert_eq!(launch_target(target), LaunchTarget::Path, "{target:?}");
    }
    let long = format!("shell:AppsFolder\\{}", "a".repeat(MAX_APP_ID_LENGTH + 1));
    assert_eq!(launch_target(&long), LaunchTarget::Path);
}

#[cfg(target_os = "windows")]
#[test]
fn an_unregistered_application_id_is_refused_and_a_registered_miss_is_app_not_found() {
    let error = activate("Missing.Package_0000000000000!App", None).expect_err("not installed");
    let detail = error.platform_detail.clone().unwrap_or_default();
    println!("activation refusal: {:?} {detail}", error.code);
    if detail.contains("80073CF1") || detail.contains("80270254") {
        assert_eq!(error.code, ErrorCode::AppNotFound, "{error:?}");
    }
}

#[cfg(target_os = "windows")]
#[test]
fn a_missing_package_and_a_low_resolution_display_map_to_their_win32_meanings() {
    use windows_sys::Win32::Foundation::{
        E_APPLICATION_NOT_REGISTERED, E_MONITOR_RESOLUTION_TOO_LOW,
    };

    assert_eq!(
        hresult_from_win32(15601),
        0x8007_3CF1_u32 as i32,
        "ERROR_INSTALL_PACKAGE_NOT_FOUND is 15601, and its HRESULT is 0x80073CF1"
    );

    let missing = activation_error("Missing.Package_0000000000000!App", 0x8007_3CF1_u32 as i32);
    assert_eq!(missing.code, ErrorCode::AppNotFound, "{missing:?}");
    assert!(
        missing
            .platform_detail
            .unwrap_or_default()
            .contains("80073CF1"),
        "the detail keeps the code activation answered with"
    );

    let unregistered = activation_error(
        "Missing.Package_0000000000000!App",
        E_APPLICATION_NOT_REGISTERED,
    );
    assert_eq!(unregistered.code, ErrorCode::AppNotFound);

    let low_resolution = activation_error(
        "Missing.Package_0000000000000!App",
        E_MONITOR_RESOLUTION_TOO_LOW,
    );
    assert_eq!(low_resolution.code, ErrorCode::ActionFailed);
    assert!(
        low_resolution.message.contains("resolution"),
        "the message names the display resolution: {}",
        low_resolution.message
    );
    assert_eq!(
        low_resolution.details,
        Some(serde_json::json!({ "app_name": "Missing.Package_0000000000000!App" }))
    );
}

fn options() -> LaunchOptions {
    LaunchOptions::default()
}

fn no_attach() -> LaunchOptions {
    let mut launch = options();
    launch.attach_if_running = false;
    launch
}

#[test]
fn a_running_packaged_app_refuses_a_launch_that_required_a_fresh_instance() {
    use super::super::launch_attach::refuse_if_running;

    let error = refuse_if_running("Pkg_1234567890abc!App", &[ProcessId::new(7)])
        .expect_err("running instance refuses");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(
        error.disposition,
        agent_desktop_core::DeliverySemantics::not_delivered()
    );
    assert!(refuse_if_running("Pkg_1234567890abc!App", &[]).is_ok());
}

#[test]
fn a_process_table_read_failure_fails_closed_instead_of_activating() {
    let mut listed = false;
    let error = start_decision(
        "Pkg_1234567890abc!App",
        &no_attach(),
        |_| {
            Err(AdapterError::internal(
                "The process table could not be read",
            ))
        },
        || {
            listed = true;
            None
        },
    )
    .expect_err("a launch that may not attach refuses when the table is unreadable");

    assert_eq!(error.code, ErrorCode::Internal);
    assert!(
        !listed,
        "the window list is not read after a failed table read"
    );
    assert_eq!(
        before_launch(error).disposition,
        agent_desktop_core::DeliverySemantics::not_delivered(),
        "the refusal is not delivered, the way the classic launch's own table failure is"
    );
}

#[test]
fn a_process_table_read_failure_fails_closed_when_an_attach_was_allowed() {
    let error = start_decision(
        "Pkg_1234567890abc!App",
        &options(),
        |_| {
            Err(AdapterError::internal(
                "The process table could not be read",
            ))
        },
        || None,
    )
    .expect_err("the launch cannot decide without the table");

    assert_eq!(error.code, ErrorCode::Internal);
}

#[test]
fn a_launch_the_activation_manager_must_serve_never_reads_the_table() {
    let mut asks_to_activate = options();
    asks_to_activate.activate = true;
    let mut carries_arguments = options();
    carries_arguments.args = vec!["--flag".to_string()];
    for launch in [asks_to_activate, carries_arguments] {
        let mut read = false;
        let start = start_decision(
            "Pkg_1234567890abc!App",
            &launch,
            |_| {
                read = true;
                Ok(vec![ProcessId::new(7)])
            },
            || None,
        )
        .expect("the activation manager serves the launch");

        assert_eq!(start, Start::Activate);
        assert!(!read, "only a bare attach needs the process table");
    }
}

#[test]
fn a_running_instance_that_shows_a_window_is_attached_without_activation() {
    let start = start_decision(
        "Pkg_1234567890abc!App",
        &options(),
        |_| Ok(vec![ProcessId::new(7)]),
        || Some([7].into_iter().collect()),
    )
    .expect("one windowed instance is attached to");

    assert_eq!(start, Start::Attach(ProcessId::new(7)));
}

#[test]
fn a_running_instance_with_no_window_is_activated_so_it_can_show_one() {
    let start = start_decision(
        "Pkg_1234567890abc!App",
        &options(),
        |_| Ok(vec![ProcessId::new(7)]),
        || Some(HashSet::new()),
    )
    .expect("an instance without a window cannot be attached to");

    assert_eq!(start, Start::Activate);
}

#[test]
fn several_running_instances_that_show_windows_are_ambiguous() {
    let error = start_decision(
        "Pkg_1234567890abc!App",
        &options(),
        |_| Ok(vec![ProcessId::new(7), ProcessId::new(8)]),
        || Some([7, 8].into_iter().collect()),
    )
    .expect_err("a bare attach has to choose one instance");

    assert_eq!(error.code, ErrorCode::AmbiguousTarget);
}

#[test]
fn a_failed_table_read_is_an_error_not_an_empty_table() {
    let error = running_pids_with("Pkg_1234567890abc!App", || {
        Err(AdapterError::internal(
            "The process table could not be read",
        ))
    })
    .expect_err("the read failure is reported");

    assert_eq!(error.code, ErrorCode::Internal);
}

#[test]
fn arguments_reach_the_activation_quoted_in_order() {
    let mut launch = options();
    launch.args = vec!["a b".to_string(), "c".to_string()];
    let text = activation_arguments(&launch).expect("args").expect("some");
    assert!(text.contains("a b"));
    assert!(text.ends_with(" c"));
    assert_eq!(activation_arguments(&options()).expect("none"), None);
}

#[test]
fn env_and_cwd_are_refused_instead_of_dropped() {
    let mut with_env = options();
    with_env.env.insert("K".to_string(), "V".to_string());
    let mut with_cwd = options();
    with_cwd.cwd = Some(std::path::PathBuf::from("C:\\work"));
    for launch in [with_env, with_cwd] {
        let error = activation_arguments(&launch).expect_err("refused");
        assert_eq!(error.code, ErrorCode::InvalidArgs);
    }
}
