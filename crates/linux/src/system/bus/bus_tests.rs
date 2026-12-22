use super::*;
use crate::tree::test_support::helpers::p2p_pair;
use zbus::Message;

pub(crate) fn publish(bus: &SharedBus, client: zbus::Connection) {
    let _ = cached_connection::get(&bus.slot, Deadline::after(5_000).unwrap(), |_, _| {
        Ok(client)
    })
    .unwrap();
}

pub(crate) fn connected(client: zbus::Connection) -> SharedBus {
    let bus = SharedBus::default();
    let _connection = cached_connection::get(&bus.slot, Deadline::after(5_000).unwrap(), |_, _| {
        Ok(client)
    })
    .unwrap();
    bus
}

struct Registry {
    attempts: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

#[zbus::interface(name = "org.a11y.atspi.Registry")]
impl Registry {
    fn register_event(
        &self,
        event: &str,
        properties: Vec<String>,
        app: &str,
    ) -> zbus::fdo::Result<()> {
        assert_eq!(event, "window:activate");
        assert!(properties.is_empty());
        assert!(app.is_empty());
        if self
            .attempts
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            == 0
        {
            Err(zbus::fdo::Error::Failed("registration refused".into()))
        } else {
            Ok(())
        }
    }
}

#[test]
fn failed_event_registration_propagates_and_a_later_attempt_succeeds() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let attempts = Arc::new(AtomicUsize::new(0));
    let bus = SharedBus::default();
    let mut servers = Vec::new();
    for attempt in 0..2 {
        let (client, server) = p2p_pair(|builder| {
            builder
                .serve_at(
                    REGISTRY_PATH,
                    Registry {
                        attempts: attempts.clone(),
                    },
                )
                .expect("registry interface")
        });
        servers.push(server);
        let ready = announce_if(
            &bus,
            ClientState::Closed,
            ClientEvent::Read,
            &client,
            Deadline::after(5_000).expect("registration deadline"),
        );
        if attempt == 0 {
            let error = ready.expect_err("a refused registration must reject the connection");
            assert!(
                error
                    .platform_detail
                    .unwrap()
                    .contains("registration refused")
            );
        } else {
            ready.expect("registration retry");
        }
        assert_eq!(attempts.load(Ordering::SeqCst), attempt + 1);
    }
}

fn method_error(name: &str) -> zbus::Error {
    let call = Message::method_call("/probe", "Probe")
        .and_then(|builder| builder.build(&()))
        .expect("a method call message must build");
    let reply = Message::error(&call.header(), name)
        .and_then(|builder| builder.build(&()))
        .expect("an error reply must build");
    zbus::Error::MethodError(name.try_into().expect("a valid error name"), None, reply)
}

#[test]
fn a_reply_timeout_and_an_elapsed_deadline_are_both_timeouts() {
    let timed_out = zbus::Error::InputOutput(std::sync::Arc::new(std::io::Error::from(
        ErrorKind::TimedOut,
    )));
    assert_eq!(classify(&timed_out).code, ErrorCode::Timeout);

    let expired = Deadline::after(0).expect("a zero deadline builds");
    let error = SharedBus::default()
        .get(expired)
        .expect_err("an expired deadline must not reach the bus");
    assert_eq!(error.code, ErrorCode::Timeout);
}

#[test]
fn an_unrecognised_method_error_is_internal_and_names_the_error() {
    let error = classify(&method_error("org.example.Error.Unheard"));
    assert_eq!(error.code, ErrorCode::Internal);
    assert!(
        error
            .platform_detail
            .is_some_and(|detail| detail.contains("org.example.Error.Unheard"))
    );
}

#[test]
fn only_a_transport_failure_drops_the_cached_connection() {
    let broken = zbus::Error::InputOutput(std::sync::Arc::new(std::io::Error::from(
        ErrorKind::BrokenPipe,
    )));
    let slow = zbus::Error::InputOutput(std::sync::Arc::new(std::io::Error::from(
        ErrorKind::TimedOut,
    )));
    assert!(is_connection_failure(&broken));
    assert!(!is_connection_failure(&slow));
    assert!(!is_connection_failure(&method_error(
        "org.example.Error.Unheard"
    )));
}

struct Owner(std::sync::Arc<std::sync::atomic::AtomicU32>);

#[zbus::interface(name = "org.freedesktop.DBus")]
impl Owner {
    fn get_name_owner(&self, _name: &str) -> String {
        format!(":1.{}", self.0.load(std::sync::atomic::Ordering::SeqCst))
    }

    #[zbus(name = "GetConnectionUnixProcessID")]
    fn get_connection_unix_process_id(&self, _name: &str) -> u32 {
        std::process::id()
    }
}

struct Listener(std::sync::Arc<std::sync::atomic::AtomicUsize>);

#[zbus::interface(name = "org.a11y.atspi.Registry")]
impl Listener {
    fn register_event(&self, _event: &str, _properties: Vec<String>, _app: &str) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

#[test]
fn a_registry_owner_change_invalidates_the_read_and_registers_the_replacement() {
    use crate::system::context::cached_connection::ReadView;
    use std::sync::{
        Arc,
        atomic::{AtomicU32, AtomicUsize, Ordering},
    };

    let owner = Arc::new(AtomicU32::new(1));
    let registrations = Arc::new(AtomicUsize::new(0));
    let (client, server) = p2p_pair(|builder| {
        builder
            .serve_at("/org/freedesktop/DBus", Owner(owner.clone()))
            .unwrap()
            .serve_at(REGISTRY_PATH, Listener(registrations.clone()))
            .unwrap()
    });
    let _server = server;
    let bus = connected(client);
    let deadline = || Deadline::after(5_000).unwrap();
    let old = ReadView::begin(&bus, deadline()).unwrap();
    old.finish(deadline()).unwrap();
    owner.store(2, Ordering::SeqCst);
    assert_eq!(
        old.finish(deadline()).unwrap_err().code,
        ErrorCode::Internal
    );
    let fresh = ReadView::begin(&bus, deadline()).unwrap();
    fresh.finish(deadline()).unwrap();
    assert_eq!(registrations.load(Ordering::SeqCst), 2);
}

#[test]
fn a_probe_connection_never_sends_register_event() {
    use std::sync::{Arc, atomic::AtomicUsize, atomic::Ordering};

    let registrations = Arc::new(AtomicUsize::new(0));
    let (client, _server) = p2p_pair(|builder| {
        builder
            .serve_at(REGISTRY_PATH, Listener(registrations.clone()))
            .unwrap()
    });
    let bus = SharedBus::default();
    let deadline = || Deadline::after(5_000).unwrap();
    announce_if(
        &bus,
        ClientState::Closed,
        ClientEvent::Probe,
        &client,
        deadline(),
    )
    .unwrap();
    assert_eq!(registrations.load(Ordering::SeqCst), 0);
    announce_if(
        &bus,
        ClientState::Closed,
        ClientEvent::Read,
        &client,
        deadline(),
    )
    .unwrap();
    assert_eq!(registrations.load(Ordering::SeqCst), 1);
}

#[test]
fn a_probe_reuses_the_announced_connection_and_never_opens_another() {
    let (client, _server) = p2p_pair(|builder| builder);
    let guid = client.server_guid().clone();
    let bus = connected(client);
    let probed = bus.probe(Deadline::after(5_000).unwrap()).unwrap();
    assert_eq!(probed.inner().server_guid(), &guid);
}

#[test]
fn a_probe_with_no_time_left_never_reaches_the_bus() {
    let expired = Deadline::after(0).unwrap();
    let error = SharedBus::default().probe(expired).unwrap_err();
    assert_eq!(error.code, ErrorCode::Timeout);
}

fn announced_bus() -> SharedBus {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let registrations = Arc::new(AtomicUsize::new(0));
    let (client, _server) = p2p_pair(|builder| {
        builder
            .serve_at(REGISTRY_PATH, Listener(registrations.clone()))
            .expect("registry interface")
    });
    let bus = SharedBus::default();
    announce_if(
        &bus,
        ClientState::Closed,
        ClientEvent::Read,
        &client,
        Deadline::after(5_000).expect("registration deadline"),
    )
    .expect("a registered listener");
    assert_eq!(registrations.load(Ordering::SeqCst), 1);
    bus
}

#[test]
fn one_bus_leaving_keeps_the_settle_the_next_bus_still_owes() {
    const CHILD: &str = "AD_BUS_SETTLE_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "--exact",
                "system::bus::tests::one_bus_leaving_keeps_the_settle_the_next_bus_still_owes",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .expect("isolated test starts");
        assert!(output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("1 passed; 0 failed"),
            "{output:?}"
        );
        return;
    }

    let first = announced_bus();
    let second = announced_bus();

    assert_eq!(
        first.release_announcement(),
        Duration::ZERO,
        "a client that leaves while another is still announced must not wait"
    );
    assert!(!first.holds_announcement());
    assert!(second.holds_announcement());

    crate::input::x11::key_settle::mark_key_sent();
    let waited = second.release_announcement();
    assert!(
        waited > Duration::from_millis(150),
        "the last announced client must settle for the key this process sent: {waited:?}"
    );
}
