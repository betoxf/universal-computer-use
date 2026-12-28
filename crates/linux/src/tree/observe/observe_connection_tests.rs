use std::os::unix::net::UnixStream;

use agent_desktop_core::Deadline;

use crate::system::bus::tests::connected;

fn pair() -> zbus::Connection {
    let (client, server) = UnixStream::pair().unwrap();
    let (client, server) = zbus::block_on(futures_lite::future::zip(
        zbus::connection::Builder::async_io_unix_stream(client)
            .p2p()
            .build(),
        zbus::connection::Builder::async_io_unix_stream(server)
            .server(zbus::Guid::generate())
            .unwrap()
            .p2p()
            .build(),
    ));
    std::mem::forget(server.unwrap());
    client.unwrap()
}

fn deadline() -> Deadline {
    Deadline::after(5_000).unwrap()
}

#[test]
fn every_read_of_one_observation_gets_the_connection_the_first_read_got() {
    let first = pair();
    let bus = connected(first.clone());
    bus.observing(|| {
        let token = bus.get(deadline()).unwrap();
        let replacement = pair();
        bus.forget_cached();
        crate::system::bus::tests::publish(&bus, replacement.clone());
        let walk = bus.get(deadline()).unwrap();
        let placement = bus.get(deadline()).unwrap();
        assert_eq!(token.inner().server_guid(), first.server_guid());
        assert_eq!(walk.inner().server_guid(), token.inner().server_guid());
        assert_eq!(placement.inner().server_guid(), token.inner().server_guid());
    });
}

#[test]
fn a_connection_that_closed_mid_observation_fails_the_observation_and_the_next_one_starts_fresh() {
    let first = pair();
    let bus = connected(first.clone());
    let replacement = pair();
    bus.observing(|| {
        let _ = bus.get(deadline()).unwrap();
        zbus::block_on(first.close()).unwrap();
        crate::system::bus::tests::publish(&bus, replacement.clone());
        let error = bus.get(deadline()).unwrap_err();
        assert_eq!(error.code, agent_desktop_core::ErrorCode::Internal);
        assert!(error.message.contains("lost"));
        assert!(bus.get(deadline()).is_err());
    });
    let fresh = bus.observing(|| bus.get(deadline()).unwrap());
    assert_eq!(fresh.inner().server_guid(), replacement.server_guid());
}

#[test]
fn outside_an_observation_each_read_follows_the_slot() {
    let first = pair();
    let bus = connected(first.clone());
    let _ = bus.get(deadline()).unwrap();
    let replacement = pair();
    bus.forget_cached();
    crate::system::bus::tests::publish(&bus, replacement.clone());
    let next = bus.get(deadline()).unwrap();
    assert_eq!(next.inner().server_guid(), replacement.server_guid());
}
