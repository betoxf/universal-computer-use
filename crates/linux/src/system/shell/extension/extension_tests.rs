use std::cell::Cell;

use zbus::zvariant::OwnedValue;

use super::*;
use crate::system::context::service_owner::PeerLocality;

const STATES: [ExtensionState; 3] = [
    ExtensionState::Unavailable,
    ExtensionState::Connected,
    ExtensionState::Degraded,
];

fn method_error(name: &str) -> zbus::Error {
    let call = zbus::message::Message::method_call("/probe", "Probe")
        .and_then(|builder| builder.build(&()))
        .expect("a method call message must build");
    let reply = zbus::message::Message::error(&call.header(), name)
        .and_then(|builder| builder.build(&()))
        .expect("an error reply must build");
    zbus::Error::MethodError(name.try_into().expect("a valid error name"), None, reply)
}

#[test]
fn every_state_names_itself_for_status() {
    let names: Vec<&str> = STATES.iter().map(|state| state.as_str()).collect();
    assert_eq!(names, ["unavailable", "connected", "degraded"]);
}

#[test]
fn off_wayland_the_extension_is_unavailable_and_never_asked() {
    use crate::system::display::session_capabilities::DesktopTransport;
    let caps = SessionCapabilities::for_test(DesktopTransport::X11Native(":9".into()), None);
    let deadline = Deadline::after(1_000).expect("a deadline");
    assert_eq!(state(&caps, deadline), ExtensionState::Unavailable);
}

#[test]
fn only_a_local_attested_display_owner_is_the_extension_owner() {
    use Owner::{Desktop, Other, Unproven};
    let local = PeerLocality::Local(41);
    let table = [
        (local, Some(true), Desktop),
        (local, Some(false), Other),
        (local, None, Unproven),
        (PeerLocality::Namespaced, Some(true), Other),
        (PeerLocality::Unavailable, Some(true), Unproven),
    ];
    for (locality, inspected, want) in table {
        assert_eq!(
            owner_of(locality, || inspected),
            want,
            "{locality:?} {inspected:?}"
        );
    }
    let asked = Cell::new(false);
    assert_eq!(
        owner_of(PeerLocality::Namespaced, || {
            asked.set(true);
            Some(true)
        }),
        Other
    );
    assert!(!asked.get());
}

#[test]
fn only_a_definitive_protocol_mismatch_degrades_the_version_read() {
    use ExtensionState::{Connected, Degraded, Unavailable};
    assert_eq!(
        version_state(Ok(OwnedValue::from(PROTOCOL_VERSION))),
        Connected
    );
    assert_eq!(
        version_state(Ok(OwnedValue::from(PROTOCOL_VERSION + 1))),
        Degraded
    );
    assert_eq!(version_state(Ok(OwnedValue::from(true))), Degraded);
    for name in [
        "org.freedesktop.DBus.Error.UnknownProperty",
        "org.freedesktop.DBus.Error.InvalidArgs",
    ] {
        assert_eq!(version_state(Err(method_error(name))), Degraded, "{name}");
    }
    for name in [
        "org.freedesktop.DBus.Error.NoReply",
        "org.freedesktop.DBus.Error.AccessDenied",
        "org.freedesktop.DBus.Error.UnknownMethod",
    ] {
        assert_eq!(
            version_state(Err(method_error(name))),
            Unavailable,
            "{name}"
        );
    }
    assert_eq!(
        version_state(Err(zbus::Error::InputOutput(std::sync::Arc::new(
            std::io::Error::from(std::io::ErrorKind::TimedOut)
        )))),
        Unavailable
    );
}
