use std::path::PathBuf;
use std::time::{Duration, Instant};

use agent_desktop_core::AppInventoryQuery;

use crate::system::bus::recovery_fixture::{CHILD, Fixture, await_file};
use crate::system::context::inventory;

use super::*;

const REGISTRY_TEST: &str =
    "system::bus::recovery_tests::lost_bus_never_activates_an_empty_replacement_registry";
const PROBE_TEST: &str = "system::bus::recovery_tests::a_lost_bus_probe_reports_the_loss";

fn deadline() -> Deadline {
    Deadline::after(5_000).expect("a five second deadline")
}

#[test]
fn lost_bus_never_activates_an_empty_replacement_registry() {
    if let Some(directory) = std::env::var_os(CHILD) {
        let directory = PathBuf::from(directory);
        let bus = SharedBus::default();
        inventory::query(&bus, AppInventoryQuery::All, deadline()).expect("the first read");
        let guid = bus
            .get(deadline())
            .expect("the announced connection")
            .inner()
            .server_guid()
            .to_string();
        std::fs::write(directory.join("connected"), "").expect("the connected marker");
        await_file(&directory.join("stopped"));
        for _ in 0..3 {
            let error = inventory::query(
                &bus,
                AppInventoryQuery::Exact {
                    name: "still-running-app",
                    bundle_id: None,
                },
                deadline(),
            )
            .expect_err("a lost bus must fail the read");
            assert_eq!(error.code, ErrorCode::Internal, "{error:?}");
        }
        std::fs::write(directory.join("loss-observed"), "").expect("the loss marker");
        await_file(&directory.join("restored"));
        inventory::query(&bus, AppInventoryQuery::All, deadline())
            .expect("the read after relaunch");
        assert_ne!(
            bus.get(deadline())
                .expect("the reconnected bus")
                .inner()
                .server_guid()
                .as_str(),
            guid
        );
        return;
    }

    let mut fixture = Fixture::start("registry");
    let child = fixture.spawn(REGISTRY_TEST);
    fixture.await_marker("connected");
    fixture.stop_accessibility();
    std::fs::write(fixture.path("stopped"), "").expect("the stopped marker");
    let child = fixture.await_marker_or_failure(child, "loss-observed");
    assert!(
        !fixture.activated_a_replacement(),
        "a lost bus must not activate an empty replacement"
    );
    fixture.relaunch();
    std::fs::write(fixture.path("restored"), "").expect("the restored marker");
    fixture.finish(child);
}

#[test]
fn a_lost_bus_probe_reports_the_loss() {
    if let Some(directory) = std::env::var_os(CHILD) {
        let directory = PathBuf::from(directory);
        let bus = SharedBus::default();
        let guid = bus
            .get(deadline())
            .expect("the first read establishes the announced connection")
            .inner()
            .server_guid()
            .to_string();
        std::fs::write(directory.join("connected"), "").expect("the connected marker");
        await_file(&directory.join("stopped"));
        let until = Instant::now() + Duration::from_secs(10);
        let mut lost = None;
        while Instant::now() < until {
            match bus.get(deadline()) {
                Ok(_) => std::thread::sleep(Duration::from_millis(20)),
                Err(error) => {
                    lost = Some(error);
                    break;
                }
            }
        }
        let lost = lost.expect("the established accessibility bus must be observed as lost");
        assert_eq!(lost.code, ErrorCode::Internal, "{lost:?}");
        let probed = bus
            .probe(deadline())
            .expect_err("a probe of a lost bus must report the loss");
        assert_eq!(probed.code, ErrorCode::Internal, "{probed:?}");
        std::fs::write(directory.join("probe-loss-observed"), "").expect("the probe loss marker");
        await_file(&directory.join("restored"));
        let relaunched = bus
            .probe(deadline())
            .expect("an externally relaunched bus answers the probe");
        assert!(
            !relaunched.inner().is_closed(),
            "the probe reconnects to the relaunched bus"
        );
        assert_ne!(
            bus.get(deadline())
                .expect("the announced connection reopens")
                .inner()
                .server_guid()
                .as_str(),
            guid
        );
        return;
    }

    let mut fixture = Fixture::start("probe");
    let child = fixture.spawn(PROBE_TEST);
    fixture.await_marker("connected");
    fixture.stop_accessibility();
    std::fs::write(fixture.path("stopped"), "").expect("the stopped marker");
    let child = fixture.await_marker_or_failure(child, "probe-loss-observed");
    assert!(
        !fixture.activated_a_replacement(),
        "a probe of a lost bus must not activate a replacement"
    );
    fixture.relaunch();
    std::fs::write(fixture.path("restored"), "").expect("the restored marker");
    fixture.finish(child);
}
