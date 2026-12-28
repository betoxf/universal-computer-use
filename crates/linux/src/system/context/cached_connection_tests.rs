use super::*;
use crate::tree::test_support::helpers::p2p_pair;

fn pair() -> (Connection, Connection) {
    p2p_pair(|builder| builder)
}

fn endpoints(variables: &[(&str, &str)]) -> Endpoints {
    Endpoints::read(&|name| {
        variables
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| OsString::from(value))
    })
}

fn bus_a() -> Endpoints {
    endpoints(&[("DBUS_SESSION_BUS_ADDRESS", "unix:path=/tmp/a/bus")])
}

fn bus_b() -> Endpoints {
    endpoints(&[("DBUS_SESSION_BUS_ADDRESS", "unix:path=/tmp/b/bus")])
}

#[test]
fn the_slot_state_tells_never_opened_from_live_and_lost() {
    let slot = Mutex::new(None);
    assert!(matches!(state(&slot, &bus_a()), SlotState::NeverOpened));
    let (connection, _server) = pair();
    slot.lock().unwrap().replace(CachedConnection {
        endpoints: bus_a(),
        connection: Some(connection.clone()),
    });
    assert!(matches!(
        state(&slot, &bus_a()),
        SlotState::Live(live) if live.server_guid() == connection.server_guid()
    ));
    forget(&slot, &connection);
    assert!(matches!(state(&slot, &bus_a()), SlotState::Lost));
    let (fresh, _fresh_server) = pair();
    slot.lock().unwrap().as_mut().unwrap().connection = Some(fresh.clone());
    assert!(matches!(state(&slot, &bus_a()), SlotState::Live(_)));
    zbus::block_on(fresh.close()).unwrap();
    assert!(matches!(state(&slot, &bus_a()), SlotState::Lost));
    slot.lock().unwrap().as_mut().unwrap().endpoints = bus_b();
    assert!(matches!(state(&slot, &bus_a()), SlotState::NeverOpened));
}

#[test]
fn a_session_change_or_closed_transport_reopens_without_caching_failures() {
    let deadline = || Deadline::after(5_000).unwrap();
    let (old, _old_server) = pair();
    let (fresh, _fresh_server) = pair();
    let slot = Mutex::new(Some(CachedConnection {
        endpoints: bus_b(),
        connection: Some(old.clone()),
    }));
    let connected = get(&slot, deadline(), |_, _| Ok(fresh.clone())).unwrap();
    assert_eq!(connected.server_guid(), fresh.server_guid());
    assert_ne!(connected.server_guid(), old.server_guid());
    forget(&slot, &old);
    assert_eq!(
        get(&slot, deadline(), |_, _| panic!("reuse live generation"))
            .unwrap()
            .server_guid(),
        fresh.server_guid()
    );
    zbus::block_on(connected.close()).unwrap();
    assert!(
        get(&slot, deadline(), |_, _| Err(AdapterError::internal(
            "open failed"
        )))
        .is_err()
    );
    assert!(slot.lock().unwrap().as_ref().unwrap().connection.is_none());
    let (replacement, _replacement_server) = pair();
    assert_eq!(
        get(&slot, deadline(), |_, _| Ok(replacement.clone()))
            .unwrap()
            .server_guid(),
        replacement.server_guid()
    );
    assert!(
        get(&slot, Deadline::after(0).unwrap(), |_, _| panic!(
            "expired budget"
        ))
        .is_err()
    );
    forget(&slot, &replacement);
    assert!(slot.lock().unwrap().as_ref().unwrap().connection.is_none());
}

#[test]
fn a_change_of_endpoint_between_sample_and_open_is_never_published() {
    let slot = Mutex::new(None);
    let sampled = std::cell::Cell::new(0);
    let sample = || {
        sampled.set(sampled.get() + 1);
        if sampled.get() == 1 { bus_a() } else { bus_b() }
    };
    let (opened, _server) = pair();
    let mut received = None;
    let returned = get_sampling(
        &slot,
        Deadline::after(5_000).unwrap(),
        &sample,
        |endpoints, _| {
            received = Some(endpoints.clone());
            Ok(opened.clone())
        },
    )
    .unwrap();
    assert_eq!(received, Some(bus_a()));
    assert_eq!(returned.server_guid(), opened.server_guid());
    assert!(slot.lock().unwrap().is_none());
}

#[test]
fn an_unchanged_endpoint_publishes_the_opened_connection() {
    let slot = Mutex::new(None);
    let (opened, _server) = pair();
    let _ = get_sampling(&slot, Deadline::after(5_000).unwrap(), &bus_a, |_, _| {
        Ok(opened.clone())
    })
    .unwrap();
    assert!(matches!(state(&slot, &bus_a()), SlotState::Live(_)));
}

#[test]
fn an_edit_of_only_the_desktop_type_keeps_a_lost_bus_lost() {
    let slot = Mutex::new(None);
    let (opened, _server) = pair();
    let before = endpoints(&[
        ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/tmp/a/bus"),
        ("XDG_SESSION_TYPE", "x11"),
        ("DISPLAY", ":1"),
    ]);
    let after = endpoints(&[
        ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/tmp/a/bus"),
        ("XDG_SESSION_TYPE", "wayland"),
        ("WAYLAND_DISPLAY", "wayland-0"),
    ]);
    let _ = get_sampling(
        &slot,
        Deadline::after(5_000).unwrap(),
        &|| before.clone(),
        |_, _| Ok(opened.clone()),
    )
    .unwrap();
    forget(&slot, &opened);
    assert!(matches!(state(&slot, &before), SlotState::Lost));
    assert!(matches!(state(&slot, &after), SlotState::Lost));
    assert!(matches!(state(&slot, &bus_b()), SlotState::NeverOpened));
}

#[test]
fn the_session_address_follows_the_variable_then_the_runtime_directory() {
    assert_eq!(bus_a().session_address(), "unix:path=/tmp/a/bus");
    let runtime = endpoints(&[("XDG_RUNTIME_DIR", "/run/user/7")]);
    assert_eq!(runtime.session_address(), "unix:path=/run/user/7/bus");
}

#[test]
fn an_empty_variable_is_unset_like_the_endpoint_scope_reads_it() {
    let empty = endpoints(&[
        ("DBUS_SESSION_BUS_ADDRESS", ""),
        ("XDG_RUNTIME_DIR", ""),
        ("AT_SPI_BUS_ADDRESS", ""),
    ]);
    assert_eq!(empty, endpoints(&[]));
    assert!(empty.session_address().ends_with("/bus"));
}
