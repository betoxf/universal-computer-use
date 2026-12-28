//! The AppKit launch request must carry the instance a launch attaches to, and
//! must carry no instance when the launch is meant to select one.

use super::*;
use crate::system::launch_target_verifier::TargetVerifier;
use crate::system::process::process_identity;

fn own_pid() -> i32 {
    i32::try_from(std::process::id()).expect("the test process id fits a pid_t")
}

fn own_instance() -> String {
    process_identity::token_for_pid(own_pid())
        .expect("the test process identity reads")
        .expect("the test process has an identity")
}

fn addressed(identifier: &str, bundle_id: Option<&str>) -> WorkspaceTarget {
    let app = AppInfo {
        aliases: Vec::new(),
        name: "Fixture".into(),
        pid: agent_desktop_core::ProcessId::new(u32::try_from(own_pid()).unwrap()),
        bundle_id: bundle_id.map(str::to_owned),
        process_instance: Some(own_instance()),
        presentation: None,
    };
    WorkspaceTarget::for_instance(own_pid(), &own_instance(), identifier, &app)
}

fn arguments(documents: &[&str]) -> LaunchArguments {
    LaunchArguments {
        documents: documents.iter().map(|path| (*path).into()).collect(),
        plain: Vec::new(),
    }
}

#[test]
fn an_attaching_request_carries_the_instance_the_proof_reads_back() {
    let target = addressed("com.example.editor", Some("com.example.editor"));

    let request = request_json(
        "com.example.editor",
        &LaunchOptions::default(),
        &arguments(&["/tmp/fixture-document"]),
        Some(&target),
    );

    assert_eq!(request["target"]["pid"], own_pid());
    assert_eq!(request["target"]["instance"], own_instance());
    assert_eq!(
        request["target"]["expected_bundle_id"],
        "com.example.editor"
    );
    assert_eq!(request["documents"][0], "/tmp/fixture-document");
    assert_eq!(request["require_fresh"], false);

    let encoded = serde_json::to_vec(&request).expect("the request encodes");
    let proof = TargetVerifier::from_request(&encoded).expect("the request addresses an instance");
    assert_eq!(proof.instance, own_instance());
    assert_eq!(
        proof.expected_bundle_id.as_deref(),
        Some("com.example.editor")
    );
}

#[test]
fn a_selecting_request_carries_no_instance_and_an_unnamed_one_no_bundle() {
    let selecting = LaunchOptions {
        attach_if_running: false,
        ..Default::default()
    };

    let fresh = request_json("Fixture", &selecting, &arguments(&[]), None);
    let unnamed = request_json(
        "Fixture Editor",
        &LaunchOptions::default(),
        &arguments(&[]),
        Some(&addressed("Fixture Editor", None)),
    );

    assert!(fresh["target"].is_null());
    assert_eq!(fresh["require_fresh"], true);
    assert!(TargetVerifier::from_request(&serde_json::to_vec(&fresh).unwrap()).is_none());
    assert!(unnamed["target"]["expected_bundle_id"].is_null());
    assert_eq!(unnamed["bundle_id"], false);
    assert_eq!(unnamed["require_fresh"], false);
}

#[test]
fn a_post_dispatch_mismatch_on_an_addressed_launch_is_uncertain() {
    let target = addressed("com.example.editor", Some("com.example.editor"));
    let mismatch = AdapterError::new(
        agent_desktop_core::ErrorCode::AppUnresponsive,
        "NSWorkspace returned an application other than the one the documents were addressed to",
    );

    let addressed_error = after_dispatch(Some(&target), mismatch.clone());
    let selecting_error = after_dispatch(None, mismatch);

    assert_eq!(
        addressed_error.disposition,
        agent_desktop_core::DeliverySemantics::uncertain()
    );
    assert_eq!(
        selecting_error.disposition,
        agent_desktop_core::DeliverySemantics::delivered_unverified()
    );
}
