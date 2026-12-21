use super::*;

#[test]
fn a_snapshot_request_reads_every_row_until_the_window_capture_opts_in() {
    let request =
        ObservationRequest::snapshot(&TreeOptions::default(), Deadline::after(1_000).unwrap());

    assert!(!request.observation_mode.visible_rows);
}

#[test]
fn only_the_snapshot_tree_request_reads_menu_shortcut_descriptors() {
    let request =
        ObservationRequest::snapshot(&TreeOptions::default(), Deadline::after(1_000).unwrap());

    assert!(
        request
            .evidence_plan
            .for_raw_depth(1)
            .ref_evidence
            .descriptors
    );
    assert!(!EvidenceRequirements::snapshot().ref_evidence.descriptors);
}
