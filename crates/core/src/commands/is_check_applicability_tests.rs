use super::*;

#[test]
fn action_availability_makes_toggle_and_expand_applicable() {
    let _guard = HomeGuard::new();
    let snapshot_id = save_entry(RefEntry {
        process: crate::RefProcess {
            pid: crate::ProcessId::new(1),
            process_instance: Some("test-instance".into()),
        },
        identity: crate::RefEntryIdentity {
            retained_object: None,
            role: "cell".into(),
            name: Some("Disclosure".into()),
            value: None,
            description: None,
            native_id: None,
            proof: crate::IdentityProof::Unique,
        },
        geometry: crate::RefGeometry {
            bounds_space: None,
            bounds: None,
            bounds_hash: None,
        },
        capabilities: crate::RefCapabilities {
            states: vec![],
            available_actions: vec!["Check".into(), "Expand".into()],
        },
        source: crate::RefSource {
            source_app: None,
            source_window_id: None,
            source_window_title: None,
            source_window_bounds_hash: None,
            source_surface: crate::adapter::SnapshotSurface::Window,
            renderer_accessibility_forced: false,
        },
        scope: crate::RefScope {
            root_ref: None,
            path_is_absolute: false,
            path: smallvec::SmallVec::new(),
            chain: Default::default(),
        },
    });
    let adapter = LiveStateAdapter {
        state: Mutex::new(None),
        bounds: Mutex::new(None),
        bounds_supported: false,
        state_supported: true,
    };

    for property in [IsProperty::Checked, IsProperty::Expanded] {
        let result = execute(
            IsArgs {
                timeout_ms: None,
                ref_id: format!("@{}:e1", snapshot_id.clone()),
                property,
            },
            &adapter,
            &CommandContext::default(),
        )
        .unwrap();

        assert_eq!(result["applicable"], true);
    }
}

fn visible_without_bounds_result(offscreen: Option<bool>) -> Value {
    let snapshot_id = save_entry(entry(vec![], None, vec![]));
    let adapter = LiveStateAdapter::with_live(visible_bounds(), vec![]);
    *adapter.bounds.lock().unwrap() = None;
    adapter.state.lock().unwrap().as_mut().unwrap().offscreen = offscreen;
    execute(
        IsArgs {
            timeout_ms: None,
            ref_id: format!("@{}:e1", snapshot_id),
            property: IsProperty::Visible,
        },
        &adapter,
        &CommandContext::default(),
    )
    .unwrap()
}

#[test]
fn visible_without_bounds_agrees_with_the_gate_when_offscreen_is_known_false() {
    let _guard = HomeGuard::new();
    let result = visible_without_bounds_result(Some(false));

    assert_eq!(result["result"], true);
    assert_eq!(result["applicable"], true);
}

#[test]
fn visible_without_bounds_stays_inapplicable_when_offscreen_is_unknown() {
    let _guard = HomeGuard::new();
    let result = visible_without_bounds_result(None);

    assert_eq!(result["result"], false);
    assert_eq!(result["applicable"], false);
}

#[test]
fn expanded_is_applicable_and_false_for_a_collapsed_token_on_every_token_set() {
    let _guard = HomeGuard::new();
    let snapshot_id = save_entry(entry(vec![], None, vec![]));
    for (tokens, applicable, result) in [
        (vec![], false, false),
        (vec!["collapsed"], true, false),
        (vec!["expanded"], true, true),
        (vec!["collapsed", "expanded"], true, true),
    ] {
        let adapter = LiveStateAdapter::with_live(
            visible_bounds(),
            tokens.iter().map(|token| token.to_string()).collect(),
        );
        let answer = execute(
            IsArgs {
                timeout_ms: None,
                ref_id: format!("@{snapshot_id}:e1"),
                property: IsProperty::Expanded,
            },
            &adapter,
            &CommandContext::default(),
        )
        .unwrap();
        assert_eq!(answer["applicable"], applicable, "{tokens:?}");
        assert_eq!(answer["result"], result, "{tokens:?}");
    }
}
