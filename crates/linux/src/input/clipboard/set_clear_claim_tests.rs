use super::*;
use crate::input::clipboard::test_support::test_nonce;
use crate::input::clipboard::x11_read::Fault;

#[test]
fn a_helper_that_claims_then_dies_before_its_record_is_uncertain_not_success() {
    let world = World::new("claim-dies");
    let helper = world.helper(EXITS);
    let server = FakeServer::new(&[None, Some(200), Some(200)], &text_targets());
    let error = run_set(&world, &helper, &server, &text("hello"), 3_000).expect_err("unknown");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(error.disposition, DeliverySemantics::uncertain());
}

#[test]
fn an_owner_serving_other_bytes_is_not_verified() {
    let world = World::new("other-bytes");
    let helper = world.helper(CLAIMS);
    let server = FakeServer::new(&[None, Some(WINDOW)], &text_targets())
        .holding(Ok(Some(b"someone else".to_vec())));
    let error = run_set(&world, &helper, &server, &text("hello"), 5_000).expect_err("unverified");
    assert_eq!(error.code, ErrorCode::AppUnresponsive);
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    terminate(world.pid());
}

#[test]
fn an_owner_whose_bytes_cannot_be_read_is_not_verified() {
    let world = World::new("no-bytes");
    let helper = world.helper(CLAIMS);
    let server =
        FakeServer::new(&[None, Some(WINDOW)], &text_targets()).holding(Err(Fault::Timeout));
    let error = run_set(&world, &helper, &server, &text("hello"), 5_000).expect_err("unverified");
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    terminate(world.pid());
}

#[test]
fn an_owner_missing_a_served_target_is_not_verified() {
    let world = World::new("missing-target");
    let helper = world.helper(CLAIMS);
    let server = FakeServer::new(&[None, Some(WINDOW)], &["UTF8_STRING"]);
    let error = run_set(&world, &helper, &server, &text("hello"), 5_000).expect_err("unverified");
    assert_eq!(error.code, ErrorCode::AppUnresponsive);
    terminate(world.pid());
}

fn ends_within(child: &mut Child, limit: std::time::Duration) -> bool {
    let started = std::time::Instant::now();
    while started.elapsed() < limit {
        if child.try_wait().expect("the child status").is_some() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    false
}

#[test]
fn an_unverified_claim_retires_the_earlier_owner_and_keeps_its_own_record() {
    let world = World::new("unverified-retires");
    let mut earlier = sleeper();
    let ticks = start_ticks_of(earlier.id()).expect("start time");
    write_record(&world, earlier.id(), ticks, &test_nonce());
    let helper = world.helper(CLAIMS);
    let server = FakeServer::new(&[None, Some(WINDOW + 1)], &text_targets());
    let error = run_set(&world, &helper, &server, &text("hello"), 5_000).expect_err("unverified");
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    let ended = ends_within(&mut earlier, std::time::Duration::from_secs(2));
    terminate(Some(earlier.id()));
    let _ = earlier.wait();
    assert!(
        ended,
        "the earlier owner lost the selection to the claim and must be retired"
    );
    let names = world.record_names();
    assert_eq!(names.len(), 1, "{names:?}");
    assert!(names[0].contains(&world.nonce), "{names:?}");
    terminate(world.pid());
}
