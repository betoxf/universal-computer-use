use agent_desktop_core::ErrorCode;

use super::*;
use crate::system::{NAME_HAS_NO_OWNER, SERVICE_UNKNOWN};
use crate::tree::test_support::helpers::{client_timeout, method_error};

const FAILED: &str = "org.freedesktop.DBus.Error.Failed";
const INVALID_ARGS: &str = "org.freedesktop.DBus.Error.InvalidArgs";

fn gone_code(error: &zbus::Error, liveness: Liveness) -> Option<ErrorCode> {
    gone_error(error, liveness).map(|error| error.code)
}

#[test]
fn app_loss_outranks_object_and_field_failures() {
    for name in [SERVICE_UNKNOWN, NAME_HAS_NO_OWNER] {
        let error = method_error(name);
        assert_eq!(failure(&error), Failure::AppGone);
        for liveness in [Liveness::Alive, Liveness::TimedOut, Liveness::ObjectGone] {
            assert_eq!(gone_code(&error, liveness), Some(ErrorCode::AppNotFound));
        }
    }
    assert_eq!(
        read_failure(Failure::Suspect, Liveness::AppGone),
        ReadFailure::AppGone
    );
    assert_eq!(
        read_failure(Failure::Other, Liveness::ObjectGone),
        ReadFailure::ObjectGone
    );
}

#[test]
fn suspect_role_failure_corroborates_object_loss_but_an_answer_keeps_it_alive() {
    for name in [UNKNOWN_OBJECT, UNKNOWN_METHOD, UNKNOWN_INTERFACE] {
        let role = method_error(name);
        let liveness = Liveness::of(Some(&role));
        assert_eq!(liveness, Liveness::ObjectGone, "{name}");
        assert_eq!(
            gone_code(&method_error(name), liveness),
            Some(ErrorCode::ElementNotFound),
            "{name}"
        );
    }
    for (name, role_answered) in [
        (UNKNOWN_OBJECT, "Qt Properties.Get(Value)"),
        (UNKNOWN_INTERFACE, "Qt Properties.Get(Value)"),
        (UNKNOWN_METHOD, "GTK4 Text.GetText"),
        (INVALID_ARGS, "GTK4 Properties.Get(Value)"),
        (FAILED, "GTK3 Properties.Get(Value)"),
    ] {
        assert_eq!(
            gone_code(&method_error(name), Liveness::of(None)),
            None,
            "{role_answered}"
        );
    }
}

#[test]
fn timeout_unknown_names_and_undecodable_role_never_prove_object_loss() {
    let timeout = client_timeout();
    assert_eq!(failure(&timeout), Failure::TimedOut);
    let liveness = Liveness::of(Some(&timeout));
    assert_eq!(liveness, Liveness::TimedOut);
    for name in [
        UNKNOWN_OBJECT,
        UNKNOWN_METHOD,
        UNKNOWN_INTERFACE,
        FAILED,
        INVALID_ARGS,
        "org.example.Error.Unheard",
    ] {
        let error = method_error(name);
        if [FAILED, INVALID_ARGS, "org.example.Error.Unheard"].contains(&name) {
            assert_eq!(failure(&error), Failure::Other, "{name}");
            assert_eq!(Liveness::of(Some(&error)), Liveness::Alive, "{name}");
            assert_eq!(gone_code(&error, Liveness::Alive), None, "{name}");
        }
        assert_eq!(gone_code(&error, liveness), None, "{name}");
    }
    assert_eq!(gone_code(&timeout, liveness), None);
    assert_eq!(
        Liveness::of(Some(&zbus::Error::InvalidReply)),
        Liveness::Alive
    );
}

#[test]
fn parent_listing_proves_absence_only_when_a_successful_list_omits_the_address() {
    let sibling = vec![(":1.2".to_owned(), "/other".to_owned())];
    let listed = vec![(":1.2".to_owned(), "/node".to_owned())];
    assert!(!listing_verdict(None, ":1.2", "/node"));
    assert!(listing_verdict(Some(Some(Vec::new())), ":1.2", "/node"));
    assert!(listing_verdict(Some(Some(sibling)), ":1.2", "/node"));
    assert!(!listing_verdict(Some(Some(listed)), ":1.2", "/node"));
    assert!(!listing_verdict(Some(None), ":1.2", "/node"));
}

#[test]
fn only_the_gone_family_of_errors_corroborates_a_death() {
    for name in [UNKNOWN_OBJECT, UNKNOWN_METHOD, UNKNOWN_INTERFACE] {
        assert!(error_shows_gone(&method_error(name)), "{name}");
    }
    for name in [SERVICE_UNKNOWN, NAME_HAS_NO_OWNER, FAILED, INVALID_ARGS] {
        assert!(!error_shows_gone(&method_error(name)), "{name}");
    }
    assert!(!error_shows_gone(&client_timeout()));
}

const LIVE_BUTTON_STATES: [u32; 2] = [1_124_075_776, 0];
const LIVE_CONTAINER_STATES: [u32; 2] = [1_660_944_640, 0];
const NO_STATE: [u32; 2] = [0, 0];

#[test]
fn a_destroyed_gtk3_object_reads_an_empty_name_and_no_state() {
    assert!(answers_as_destroyed(Some(""), Some(&NO_STATE)));
}

#[test]
fn a_live_nameless_container_keeps_its_states() {
    assert!(!answers_as_destroyed(
        Some(""),
        Some(&LIVE_CONTAINER_STATES)
    ));
}

#[test]
fn a_live_button_keeps_its_name_even_when_hidden_disabled_and_unfocusable() {
    assert!(!answers_as_destroyed(
        Some("stale-beta"),
        Some(&LIVE_BUTTON_STATES)
    ));
    assert!(!answers_as_destroyed(Some("hid"), Some(&NO_STATE)));
}

#[test]
fn a_failed_name_or_state_read_proves_nothing() {
    assert!(!answers_as_destroyed(None, Some(&NO_STATE)));
    assert!(!answers_as_destroyed(Some(""), None));
}

fn read_over_the_bus(name: &'static str, states: Option<[u32; 2]>) -> bool {
    use zbus::connection::Builder;

    struct Accessible {
        name: &'static str,
        states: Option<[u32; 2]>,
    }
    #[zbus::interface(name = "org.a11y.atspi.Accessible")]
    impl Accessible {
        fn get_role(&self) -> u32 {
            43
        }
        fn get_state(&self) -> zbus::fdo::Result<Vec<u32>> {
            self.states
                .map(Vec::from)
                .ok_or_else(|| zbus::fdo::Error::Failed("no state".into()))
        }
        #[zbus(property)]
        fn name(&self) -> &str {
            self.name
        }
    }
    let (near, far) = std::os::unix::net::UnixStream::pair().expect("a socket pair");
    let (client, server) = zbus::block_on(futures_lite::future::zip(
        Builder::async_io_unix_stream(near).p2p().build(),
        Builder::async_io_unix_stream(far)
            .server(zbus::Guid::generate())
            .expect("a server guid")
            .p2p()
            .serve_at("/node", Accessible { name, states })
            .expect("the node is served")
            .build(),
    ));
    let _server = server.expect("the peer starts");
    zbus::block_on(reads_as_destroyed(
        &client.expect("the client connects"),
        &crate::tree::AtspiElement::new(":1.1", "/node", 1),
    ))
}

#[test]
fn the_bus_read_judges_the_name_and_state_set_the_node_answers() {
    assert!(read_over_the_bus("", Some(NO_STATE)));
    assert!(!read_over_the_bus("", Some(LIVE_CONTAINER_STATES)));
    assert!(!read_over_the_bus("stale-beta", Some(NO_STATE)));
    assert!(!read_over_the_bus("", None));
}

struct Parented(bool);

#[zbus::interface(name = "org.a11y.atspi.Accessible")]
impl Parented {
    #[zbus(property)]
    fn parent(&self) -> zbus::zvariant::OwnedValue {
        if self.0 {
            let path = zbus::zvariant::ObjectPath::try_from("/org/a11y/atspi/accessible/7")
                .expect("a path");
            zbus::zvariant::StructureBuilder::new()
                .add_field(":1.42")
                .add_field(path)
                .build()
                .expect("a structure")
                .try_into()
                .expect("an owned value")
        } else {
            zbus::zvariant::OwnedValue::from(7u32)
        }
    }
}

#[test]
fn the_parent_address_is_the_bus_and_path_pair_and_nothing_else() {
    for (well_formed, expected) in [
        (
            true,
            Some((
                ":1.42".to_owned(),
                "/org/a11y/atspi/accessible/7".to_owned(),
            )),
        ),
        (false, None),
    ] {
        let (client, _server) = crate::tree::test_support::helpers::p2p_pair(|builder| {
            builder
                .serve_at("/node", Parented(well_formed))
                .expect("served")
        });
        let element = crate::tree::AtspiElement::new(":1.1", "/node", 1);
        let address = zbus::block_on(super::parent_address(&client, &element));
        assert_eq!(address, expected, "well formed: {well_formed}");
    }
}
