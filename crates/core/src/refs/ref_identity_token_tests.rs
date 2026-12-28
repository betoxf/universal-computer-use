use super::*;

fn stored(token: &str) -> RefEntry {
    let mut saved = entry();
    saved.process.process_instance = Some("macos-proc-v1:10:20".into());
    saved.identity.retained_object = Some(tagged_element_token(token));
    saved
}

fn compare(saved: &RefEntry, actual: &str) -> IdentityMatch {
    identity_match(
        saved,
        &LocatorField::Absent,
        &LocatorField::Absent,
        &LocatorField::Absent,
        &IdentifierEvidence::absent().with_element_token(actual),
    )
}

#[test]
fn owned_native_tokens_are_identity_evidence() {
    assert!(is_element_token("axtok2:42:macos-proc-v1:1:2:00"));
    assert!(is_element_token("axtok1:00"));
    assert!(!is_element_token("path:0/1"));
}

#[test]
fn shipped_ref_matches_owned_live_token_for_the_same_host_and_object() {
    let saved = stored("axtok1:abcd");
    assert_eq!(
        compare(&saved, "axtok2:1:macos-proc-v1:10:20:abcd"),
        IdentityMatch::Match
    );
    assert_eq!(compare(&saved, "axtok1:abcd"), IdentityMatch::Match);
}

#[test]
fn shipped_ref_rejects_another_owner_generation_or_object() {
    let saved = stored("axtok1:abcd");
    for actual in [
        "axtok2:2:macos-proc-v1:10:20:abcd",
        "axtok2:1:macos-proc-v1:11:20:abcd",
        "axtok2:1:macos-proc-v1:10:21:abcd",
        "axtok2:1:macos-proc-v1:10:20:ffff",
        "axtok1:ffff",
        "path:abcd",
    ] {
        assert_eq!(compare(&saved, actual), IdentityMatch::NoMatch, "{actual}");
    }
}

#[test]
fn owned_refs_keep_all_owner_evidence_when_compared() {
    let saved = stored("axtok2:1:macos-proc-v1:10:20:abcd");
    assert_eq!(
        compare(&saved, "axtok2:1:macos-proc-v1:10:20:abcd"),
        IdentityMatch::Match
    );
    for actual in [
        "axtok1:abcd",
        "axtok2:1:macos-proc-v1:11:20:abcd",
        "axtok2:2:macos-proc-v1:10:20:abcd",
    ] {
        assert_eq!(compare(&saved, actual), IdentityMatch::NoMatch, "{actual}");
    }
}

#[test]
fn shipped_ref_without_a_host_instance_cannot_match_an_owned_token() {
    for instance in [None, Some(String::new())] {
        let mut saved = stored("axtok1:abcd");
        saved.process.process_instance = instance;
        assert_eq!(
            compare(&saved, "axtok2:1:macos-proc-v1:10:20:abcd"),
            IdentityMatch::Unknown
        );
    }
}

#[test]
fn every_saved_and_live_token_form_matches_only_the_same_object_and_owner() {
    let host = entry().process.pid;
    let host_instance = "macos-proc-v1:10:20";
    let owners = [
        (host, host_instance),
        (host, "macos-proc-v1:11:20"),
        (crate::ProcessId::new(host.get() + 1), host_instance),
    ];
    let mut checked = 0;
    for saved_owner in [None, Some(owners[0]), Some(owners[1]), Some(owners[2])] {
        for live_owner in [None, Some(owners[0]), Some(owners[1]), Some(owners[2])] {
            for same_object in [true, false] {
                let saved_token = match saved_owner {
                    None => "axtok1:abcd".to_string(),
                    Some((pid, instance)) => format!("axtok2:{pid}:{instance}:abcd"),
                };
                let object = if same_object { "abcd" } else { "ffff" };
                let live_token = match live_owner {
                    None => format!("axtok1:{object}"),
                    Some((pid, instance)) => format!("axtok2:{pid}:{instance}:{object}"),
                };
                let expected = match (saved_owner, live_owner) {
                    (None, None) => same_object,
                    (None, Some(live)) => same_object && live == (host, host_instance),
                    (Some(saved), Some(live)) => same_object && saved == live,
                    (Some(_), None) => false,
                };
                let actual = compare(&stored(&saved_token), &live_token);
                assert_eq!(
                    actual == IdentityMatch::Match,
                    expected,
                    "saved {saved_token} live {live_token}"
                );
                assert_ne!(actual, IdentityMatch::Unknown);
                checked += 1;
            }
        }
    }
    assert_eq!(checked, 32);
}
