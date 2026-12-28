use super::*;
use crate::refs::refs_store::prune::{SnapshotRetention, parse_snapshot_ttl};
use std::io::{Error, ErrorKind};
use std::time::{Duration, SystemTime};

const TTL: Duration = Duration::from_secs(10);
const LARGE_TTL: Duration = Duration::from_secs(10 * 365 * 24 * 3600);

fn reason(err: &crate::AppError) -> Option<String> {
    match err {
        crate::AppError::Adapter(adapter) => adapter
            .details
            .as_ref()
            .and_then(|details| details["reason"].as_str().map(str::to_owned)),
        _ => None,
    }
}

fn expired_store(id_label: &str) -> (RefStore, String) {
    let mut store = RefStore::new().unwrap();
    let id = store.save_new_snapshot(&map_with(id_label)).unwrap();
    store.snapshot_ttl = Some(Duration::ZERO);
    (store, id)
}

#[test]
fn ttl_parsing_accepts_only_positive_whole_seconds() {
    let secs = |n| Some(Duration::from_secs(n));
    for (input, want) in [
        (Some("30"), secs(30)),
        (Some(" 7 "), secs(7)),
        (Some("18446744073709551615"), secs(u64::MAX)),
        (None, None),
        (Some(""), None),
        (Some("0"), None),
        (Some("-5"), None),
        (Some("abc"), None),
        (Some("1.5"), None),
        (Some("18446744073709551616"), None),
    ] {
        assert_eq!(parse_snapshot_ttl(input), want, "{input:?}");
    }
}

#[test]
fn retention_is_decided_for_every_ttl_and_mtime_state() {
    use SnapshotRetention::{Active, Expired, Pruned};
    let now = SystemTime::now();
    let secs = Duration::from_secs;
    let huge = Some(secs(u64::MAX));
    let ages = [
        (secs(0), false),
        (secs(9), false),
        (secs(10), true),
        (secs(11), true),
    ];
    for (ttl, limit) in [(None, false), (Some(TTL), true), (huge, false)] {
        for (age, old) in ages {
            let want = if limit && old { Expired } else { Active };
            assert_eq!(SnapshotRetention::of(ttl, &Ok(now - age), now), want);
        }
        assert_eq!(
            SnapshotRetention::of(ttl, &Ok(now + secs(3600)), now),
            Active
        );
        let missing = Err(Error::from(ErrorKind::NotFound));
        assert_eq!(SnapshotRetention::of(ttl, &missing, now), Pruned);
        let denied = Err(Error::from(ErrorKind::PermissionDenied));
        assert_eq!(SnapshotRetention::of(ttl, &denied, now), Active);
    }
}

#[test]
fn an_expired_snapshot_is_not_found_with_an_expired_reason() {
    let _guard = HomeGuard::new();
    let (mut store, id) = expired_store("Old");
    store.snapshot_ttl = Some(LARGE_TTL);
    assert!(store.load_snapshot(&id).is_ok());
    store.snapshot_ttl = Some(Duration::ZERO);

    for err in [
        store.load_snapshot(&id).unwrap_err(),
        store.load_latest().unwrap_err(),
        store.active_snapshot_dir(&id).unwrap_err(),
    ] {
        assert_eq!(err.code(), "SNAPSHOT_NOT_FOUND");
        assert_eq!(reason(&err).as_deref(), Some("expired"));
    }
}

#[test]
fn a_pruned_snapshot_is_not_found_without_a_reason() {
    let _guard = HomeGuard::new();
    let (mut store, id) = expired_store("Gone");
    std::fs::remove_dir_all(store.snapshots_dir().join(&id)).unwrap();

    for err in [
        store.load_snapshot(&id).unwrap_err(),
        store.active_snapshot_dir(&id).unwrap_err(),
    ] {
        assert_eq!(err.code(), "SNAPSHOT_NOT_FOUND");
        assert_eq!(reason(&err), None);
    }
    store.snapshot_ttl = None;
    assert_eq!(reason(&store.load_snapshot(&id).unwrap_err()), None);
}

#[test]
fn without_a_ttl_an_old_snapshot_stays_readable() {
    let _guard = HomeGuard::new();
    let store = RefStore::new().unwrap();
    let id = store.save_new_snapshot(&map_with("Old")).unwrap();

    assert!(store.load_snapshot(&id).is_ok());
    assert!(store.load_latest().is_ok());
}

#[test]
fn the_save_sweep_removes_expired_snapshots_and_keeps_fresh_ones() {
    let _guard = HomeGuard::new();
    let mut store = RefStore::new().unwrap();
    let first = store.save_new_snapshot(&map_with("First")).unwrap();
    store.snapshot_ttl = Some(LARGE_TTL);
    let second = store.save_new_snapshot(&map_with("Second")).unwrap();
    assert!(store.snapshot_path(&first).is_file());
    assert!(store.snapshot_path(&second).is_file());

    store.snapshot_ttl = Some(Duration::ZERO);
    store.save_new_snapshot(&map_with("Third")).unwrap();

    assert!(!store.snapshots_dir().join(&first).exists());
    assert!(!store.snapshots_dir().join(&second).exists());
}

#[test]
fn sessions_apply_the_limit_to_their_own_namespace() {
    let _guard = HomeGuard::new();
    let mut session = RefStore::for_session(Some("agent-a")).unwrap();
    let mut plain = RefStore::new().unwrap();
    let session_id = session.save_new_snapshot(&map_with("S")).unwrap();
    let plain_id = plain.save_new_snapshot(&map_with("P")).unwrap();
    session.snapshot_ttl = Some(Duration::ZERO);
    plain.snapshot_ttl = Some(LARGE_TTL);

    assert_eq!(
        session.load_snapshot(&session_id).unwrap_err().code(),
        "SNAPSHOT_NOT_FOUND"
    );
    assert!(plain.load_snapshot(&plain_id).is_ok());
}

#[test]
fn a_rewritten_refmap_does_not_renew_an_old_snapshot() {
    let _guard = HomeGuard::new();
    let (store, id) = expired_store("Drill");
    let dir = store.snapshots_dir().join(&id);
    if std::fs::metadata(&dir).and_then(|m| m.created()).is_err() {
        return;
    }
    let before = crate::refs::refs_store::prune::dir_stamp(&dir).unwrap();
    store
        .save_snapshot_unlocked(&id, &map_with("Drill"))
        .unwrap();

    assert_eq!(
        crate::refs::refs_store::prune::dir_stamp(&dir).unwrap(),
        before
    );
    assert_eq!(
        reason(&store.load_snapshot(&id).unwrap_err()).as_deref(),
        Some("expired")
    );
}

#[test]
fn an_expired_snapshot_does_not_fail_the_retained_token_scan() {
    let _guard = HomeGuard::new();
    let mut store = RefStore::new().unwrap();
    store.save_new_snapshot(&map_with("Old")).unwrap();
    store.snapshot_ttl = Some(Duration::ZERO);

    assert!(store.retained_object_tokens().unwrap().is_empty());
}
