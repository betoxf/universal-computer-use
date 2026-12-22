use super::*;

#[test]
fn the_renderer_starts_with_an_allowlisted_environment_and_its_marker() {
    let parent = |name: &str| Some(format!("parent-{name}"));
    let command = build_command(Path::new("/bin/agent-desktop"), ":7", &parent);
    let env: Vec<_> = command
        .get_envs()
        .filter_map(|(name, value)| Some((name.to_str()?, value?.to_str()?)))
        .collect();
    assert!(env.contains(&("DISPLAY", ":7")));
    assert!(env.contains(&(CHILD_MARKER, GENERATION)));
    assert!(env.contains(&(DISPLAY_ENV, ":7")));
    assert!(env.contains(&("HOME", "parent-HOME")));
    assert!(
        !env.iter().any(|(name, _)| name.contains("LEASE")),
        "the interaction lease never reaches the renderer: {env:?}"
    );
    assert_eq!(command.get_args().next().unwrap(), CHILD_ARGUMENT);
}

#[test]
fn a_process_that_never_entered_has_no_image_to_start() {
    RENDERER_ENTRY.store(false, Ordering::Relaxed);
    assert!(image().is_none());
    RENDERER_ENTRY.store(true, Ordering::Relaxed);
    assert!(image().is_some());
}
