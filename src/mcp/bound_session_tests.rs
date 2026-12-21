use super::*;
use serde_json::json;

const IDS: [&str; 3] = ["sa", "sb", "sc"];

fn tool_at(path: &[&str]) -> Tool {
    super::super::catalog::tools()
        .into_iter()
        .find(|tool| tool.path == path)
        .expect("tool exists")
}

fn status_tool() -> Tool {
    tool_at(&["status"])
}

fn envelope(ok: bool, id: &str) -> Value {
    json!({ "ok": ok, "data": { "session_id": id } })
}

fn events() -> Vec<Event<'static>> {
    IDS.iter()
        .flat_map(|id| [Event::Started(id), Event::Ended(id)])
        .collect()
}

type Live = std::collections::BTreeSet<&'static str>;

fn walk(
    binding: Binding,
    live: Live,
    depth: usize,
    trail: &mut Vec<Event<'static>>,
    visit: &mut dyn FnMut(&Binding, &Live, &[Event<'static>]),
) {
    visit(&binding, &live, trail);
    if depth == 0 {
        return;
    }
    for event in events() {
        let mut live = live.clone();
        match event {
            Event::Started(id) => {
                live.insert(id);
            }
            Event::Ended(id) => {
                live.remove(id);
            }
        }
        let (binding, replaced) = next(binding.clone(), event);
        if let Some(replaced) = replaced {
            live.remove(replaced.as_str());
        }
        trail.push(event);
        walk(binding, live, depth - 1, trail, visit);
        trail.pop();
    }
}

fn adopted_by_oracle(trail: &[Event<'_>]) -> Option<String> {
    let mut held: Option<String> = None;
    for event in trail {
        match event {
            Event::Started(id) => held = Some((*id).to_owned()),
            Event::Ended(id) if held.as_deref() == Some(id) => held = None,
            Event::Ended(_) => {}
        }
    }
    held
}

#[test]
fn every_unbound_sequence_up_to_depth_seven_matches_the_independent_oracle() {
    let mut visited = 0_usize;
    walk(
        Binding::Unbound,
        Live::new(),
        7,
        &mut Vec::new(),
        &mut |binding, live, trail| {
            visited += 1;
            let expected = adopted_by_oracle(trail).map_or(Binding::Unbound, Binding::Adopted);
            assert_eq!(*binding, expected, "{trail:?}");
            let adopted: Live = match binding {
                Binding::Adopted(id) => IDS.iter().copied().filter(|known| known == id).collect(),
                _ => Live::new(),
            };
            assert!(live.len() <= 1, "{trail:?}");
            assert_eq!(*live, adopted, "{trail:?}");
        },
    );
    assert_eq!(visited, (0..=7).map(|n| 6_usize.pow(n)).sum::<usize>());
}

#[test]
fn a_pinned_binding_survives_every_sequence_up_to_depth_seven() {
    walk(
        Binding::Pinned,
        Live::new(),
        7,
        &mut Vec::new(),
        &mut |binding, live, trail| {
            assert_eq!(*binding, Binding::Pinned, "{trail:?}");
            assert!(live.iter().all(|id| IDS.contains(id)));
        },
    );
}

#[test]
fn only_an_adopted_session_adds_a_session_flag() {
    let base = vec!["--headed".to_owned()];
    let pinned = BoundSession::new(true);
    pinned.observe(&tool_at(&["session", "start"]), &envelope(true, "sa"));
    assert_eq!(pinned.globals(&status_tool(), &base), base);

    let session = BoundSession::new(false);
    assert_eq!(session.globals(&status_tool(), &base), base);
    session.observe(&tool_at(&["session", "start"]), &envelope(true, "sa"));
    assert_eq!(
        session.globals(&status_tool(), &base),
        ["--headed", "--session=sa"]
    );
    session.observe(&tool_at(&["session", "end"]), &envelope(true, "sa"));
    assert_eq!(session.globals(&status_tool(), &base), base);
}

#[test]
fn a_failed_start_or_an_unrelated_tool_adopts_nothing() {
    let session = BoundSession::new(false);
    session.observe(&tool_at(&["session", "start"]), &envelope(false, "sa"));
    session.observe(&tool_at(&["session", "list"]), &envelope(true, "sa"));
    session.observe(&tool_at(&["status"]), &envelope(true, "sa"));
    session.observe(
        &tool_at(&["session", "start"]),
        &json!({ "ok": true, "data": {} }),
    );
    session.observe(&tool_at(&["session", "start"]), &Value::Null);
    assert!(session.globals(&status_tool(), &[]).is_empty());
}

#[test]
fn the_session_tools_that_name_their_own_target_never_take_the_adopted_session() {
    let session = BoundSession::new(false);
    session.observe(&tool_at(&["session", "start"]), &envelope(true, "sa"));
    for path in [["session", "start"], ["session", "list"], ["session", "gc"]] {
        assert!(session.globals(&tool_at(&path), &[]).is_empty(), "{path:?}");
    }
    assert_eq!(
        session.globals(&tool_at(&["session", "end"]), &[]),
        ["--session=sa"]
    );
}

#[test]
fn a_refusal_naming_the_adopted_session_as_ended_releases_it() {
    let session = BoundSession::new(false);
    session.observe(&tool_at(&["session", "start"]), &envelope(true, "sa"));
    let refusal = |id: &str| json!({ "ok": false, "error": { "details": { "kind": "session_ended", "session_id": id } } });
    session.observe(&tool_at(&["status"]), &refusal("sb"));
    assert_eq!(
        session.globals(&tool_at(&["status"]), &[]),
        ["--session=sa"]
    );
    session.observe(&tool_at(&["status"]), &refusal("sa"));
    assert!(session.globals(&tool_at(&["status"]), &[]).is_empty());
}
