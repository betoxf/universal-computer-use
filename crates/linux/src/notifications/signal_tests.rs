use crate::tree::test_support::helpers::p2p_pair;
use std::time::Instant;

use super::*;
use crate::notifications::peer::daemon_pair;
use crate::notifications::stage::{DAEMON, SHELL};

fn send(server: &Connection, sender: &str, member: &str, id: u32) {
    let message = zbus::Message::signal(PATH, SERVICE, member)
        .unwrap()
        .sender(sender)
        .unwrap()
        .build(&(id, "key"))
        .unwrap();
    zbus::block_on(server.send(&message)).unwrap();
}

type Owner = std::sync::Arc<std::sync::Mutex<String>>;

fn listening() -> (Listening, Connection, Owner, Owner) {
    let owner = std::sync::Arc::new(std::sync::Mutex::new(DAEMON.to_owned()));
    let shell = std::sync::Arc::new(std::sync::Mutex::new(SHELL.to_owned()));
    let (client, server) = daemon_pair(&owner, &shell);
    let held = Listening::open(&client, Deadline::standard().unwrap()).unwrap();
    (held, server, owner, shell)
}

#[test]
fn only_action_signals_of_the_daemon_are_decoded() {
    let (held, server, _owner, _shell) = listening();
    send(&server, DAEMON, "ActionInvoked", 7);
    send(&server, DAEMON, "NotificationReplied", 7);
    send(&server, DAEMON, "NotificationClosed", 7);
    send(&server, ":1.77", "ActionInvoked", 9);
    assert_eq!(held.finish(Duration::from_millis(2_000)), vec![7]);
}

#[test]
fn a_signal_of_the_shell_owner_counts_beside_the_daemons() {
    let (held, server, _owner, _shell) = listening();
    send(&server, SHELL, "ActionInvoked", 8);
    send(&server, ":1.77", "ActionInvoked", 9);
    assert_eq!(held.finish(Duration::from_millis(2_000)), vec![8]);
}

#[test]
fn a_shell_that_changed_owner_voids_what_was_heard() {
    let (held, server, _owner, shell) = listening();
    send(&server, SHELL, "ActionInvoked", 8);
    *shell.lock().unwrap() = ":1.51".to_owned();
    assert!(held.finish(Duration::from_millis(1_000)).is_empty());
}

#[test]
fn a_quiet_gap_after_a_signal_ends_the_wait_before_the_budget() {
    let (held, server, _owner, _shell) = listening();
    send(&server, DAEMON, "ActionInvoked", 3);
    let started = Instant::now();
    assert_eq!(held.finish(Duration::from_millis(3_000)), vec![3]);
    assert!(started.elapsed() < Duration::from_millis(1_500));
}

#[test]
fn a_budget_with_no_signal_returns_nothing_when_it_is_spent() {
    let (held, _server, _owner, _shell) = listening();
    let started = Instant::now();
    assert!(held.finish(Duration::from_millis(250)).is_empty());
    assert!(started.elapsed() >= Duration::from_millis(200));
}

#[test]
fn arming_forgets_the_signals_held_before_it() {
    let (held, server, _owner, _shell) = listening();
    send(&server, DAEMON, "ActionInvoked", 4);
    std::thread::sleep(Duration::from_millis(100));
    held.arm();
    send(&server, DAEMON, "ActionInvoked", 5);
    assert_eq!(held.finish(Duration::from_millis(1_000)), vec![5]);
}

#[test]
fn a_daemon_that_changed_owner_voids_what_was_heard() {
    let (held, server, owner, _shell) = listening();
    send(&server, DAEMON, "ActionInvoked", 7);
    *owner.lock().unwrap() = ":1.50".to_owned();
    assert!(held.finish(Duration::from_millis(1_000)).is_empty());
}

#[test]
fn a_bus_with_no_owner_for_the_service_is_no_subscription() {
    let (client, server) = p2p_pair(|builder| builder);
    assert!(Listening::open(&client, Deadline::after(2_000).unwrap()).is_err());
    drop(server);
}
