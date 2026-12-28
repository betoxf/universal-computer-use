use super::{ACTION_INTERFACE, skipped_without};
use crate::tree::Field;
use crate::tree::properties::node_read::COMPONENT_INTERFACE;

#[test]
fn action_name_transport_loss_cannot_use_the_listed_fallback() {
    let connection = crate::tree::test_support::helpers::closed_connection();
    let element = crate::tree::AtspiElement::new(":1.1", "/button", 1);
    let error = zbus::block_on(super::action_name(
        &connection,
        &element,
        0,
        "click".to_owned(),
    ))
    .expect_err("transport loss must end observation");
    assert_eq!(error.code, agent_desktop_core::ErrorCode::Internal);
}

fn listed(names: &[&str]) -> Field<Vec<String>> {
    Field::Present(names.iter().map(|name| (*name).to_owned()).collect())
}

#[test]
fn an_advertised_interface_is_read() {
    let interfaces = listed(&[COMPONENT_INTERFACE]);
    assert!(skipped_without::<()>(&interfaces, COMPONENT_INTERFACE).is_none());
}

#[test]
fn an_unadvertised_interface_is_absent() {
    let interfaces = listed(&[COMPONENT_INTERFACE]);
    assert_eq!(
        skipped_without::<()>(&interfaces, ACTION_INTERFACE),
        Some(Field::Absent)
    );
}

#[test]
fn an_unreadable_interface_list_makes_the_dependent_field_a_failure() {
    let interfaces = Field::Failed("timed out".to_owned());
    let skipped = skipped_without::<()>(&interfaces, ACTION_INTERFACE);
    assert!(skipped.is_some_and(|field| field.is_failed()));
}

#[derive(Clone, Copy, PartialEq)]
enum BulkBehavior {
    Answers,
    Hangs,
    Refuses,
}

struct ActionFixture {
    bulk: BulkBehavior,
    count: i32,
    names_hang: bool,
    bulk_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    count_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    name_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

#[zbus::interface(name = "org.a11y.atspi.Action")]
impl ActionFixture {
    #[zbus(property, name = "NActions")]
    fn n_actions(&self) -> i32 {
        self.count_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.count
    }

    async fn get_name(&self, index: i32) -> zbus::fdo::Result<String> {
        self.name_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if self.names_hang {
            async_io::Timer::after(std::time::Duration::from_secs(30)).await;
        }
        Ok(format!("name-{index}"))
    }

    async fn get_actions(&self) -> zbus::fdo::Result<Vec<(String, String, String)>> {
        self.bulk_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        match self.bulk {
            BulkBehavior::Answers => Ok(vec![("listed".into(), String::new(), String::new())]),
            BulkBehavior::Hangs => {
                async_io::Timer::after(std::time::Duration::from_secs(30)).await;
                Ok(Vec::new())
            }
            BulkBehavior::Refuses => Err(zbus::fdo::Error::NotSupported("refused".into())),
        }
    }
}

struct ActionRun {
    actions: Field<Vec<String>>,
    elapsed: std::time::Duration,
    bulk_calls: usize,
    count_calls: usize,
    name_calls: usize,
}

fn run_actions(bulk: BulkBehavior, count: i32, names_hang: bool) -> ActionRun {
    use std::sync::{Arc, atomic::AtomicUsize, atomic::Ordering};
    use zbus::connection::Builder;
    let bulk_calls = Arc::new(AtomicUsize::new(0));
    let count_calls = Arc::new(AtomicUsize::new(0));
    let name_calls = Arc::new(AtomicUsize::new(0));
    let (near, far) = std::os::unix::net::UnixStream::pair().unwrap();
    let (client, server) = zbus::block_on(futures_lite::future::zip(
        Builder::async_io_unix_stream(near)
            .p2p()
            .method_timeout(std::time::Duration::from_secs(60))
            .build(),
        Builder::async_io_unix_stream(far)
            .server(zbus::Guid::generate())
            .unwrap()
            .p2p()
            .serve_at(
                "/node",
                ActionFixture {
                    bulk,
                    count,
                    names_hang,
                    bulk_calls: bulk_calls.clone(),
                    count_calls: count_calls.clone(),
                    name_calls: name_calls.clone(),
                },
            )
            .unwrap()
            .build(),
    ));
    let _server = server.unwrap();
    let started = std::time::Instant::now();
    let actions = zbus::block_on(super::read_actions(
        &client.unwrap(),
        &crate::tree::AtspiElement::new(":1.1", "/node", 1),
        &listed(&[ACTION_INTERFACE]),
        crate::tree::properties::absence::Liveness::Alive,
    ))
    .unwrap();
    ActionRun {
        actions,
        elapsed: started.elapsed(),
        bulk_calls: bulk_calls.load(Ordering::SeqCst),
        count_calls: count_calls.load(Ordering::SeqCst),
        name_calls: name_calls.load(Ordering::SeqCst),
    }
}

#[test]
fn an_answered_get_actions_never_reads_the_indexed_fallback() {
    let run = run_actions(BulkBehavior::Answers, 3, false);
    assert_eq!(run.actions, listed(&["name-0"]));
    assert_eq!((run.bulk_calls, run.count_calls), (1, 0));
}

#[test]
fn a_get_actions_that_never_answers_falls_back_to_indexed_names_inside_its_slice() {
    let run = run_actions(BulkBehavior::Hangs, 2, false);
    assert_eq!(run.actions, listed(&["name-0", "name-1"]));
    assert_eq!((run.bulk_calls, run.count_calls), (1, 1));
    assert!(
        run.elapsed < std::time::Duration::from_secs(3),
        "{:?}",
        run.elapsed
    );
}

#[test]
fn a_refused_get_actions_falls_back_to_indexed_names() {
    let run = run_actions(BulkBehavior::Refuses, 1, false);
    assert_eq!(run.actions, listed(&["name-0"]));
    assert_eq!(run.count_calls, 1);
}

#[test]
fn indexed_names_that_never_answer_fail_the_field_with_the_get_actions_cause() {
    let run = run_actions(BulkBehavior::Hangs, 1, true);
    assert_eq!(
        run.actions,
        Field::Failed("GetActions did not answer in time".to_owned())
    );
    assert!(
        run.elapsed < std::time::Duration::from_secs(3),
        "{:?}",
        run.elapsed
    );
}

#[test]
fn a_failing_index_stops_the_fallback_before_the_remaining_names_are_read() {
    let run = run_actions(BulkBehavior::Hangs, 100, true);
    assert_eq!(
        run.actions,
        Field::Failed("GetActions did not answer in time".to_owned())
    );
    assert!(
        run.name_calls <= super::ACTION_NAMES_IN_FLIGHT,
        "{} GetName calls were issued",
        run.name_calls
    );
    assert!(
        run.elapsed < std::time::Duration::from_secs(3),
        "{:?}",
        run.elapsed
    );
}

#[test]
fn an_out_of_range_action_count_fails_the_field_without_reading_names() {
    let run = run_actions(BulkBehavior::Refuses, 5000, false);
    assert!(run.actions.is_failed());
}

#[test]
fn an_empty_action_count_is_an_empty_list() {
    let run = run_actions(BulkBehavior::Refuses, 0, false);
    assert_eq!(run.actions, listed(&[]));
}
