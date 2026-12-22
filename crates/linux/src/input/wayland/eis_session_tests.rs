use agent_desktop_core::{AdapterError, DeliveryDisposition, ErrorCode};

use super::*;
use crate::system::test_support::scratch_dir::ScratchDir;

const TOKEN: &str = "tok_1";

fn granted(devices: u32) -> Reply {
    Reply::Started(StartAnswer::Granted {
        devices,
        restore_token: Some(TOKEN.into()),
    })
}

fn names(requests: &[&Request]) -> Vec<String> {
    requests
        .iter()
        .map(|request| match request {
            Request::Lookup(_) => "lookup".into(),
            Request::Select(selection) => {
                format!("select {} {:?}", selection.types, selection.restore_token)
            }
            Request::Finish(Ok(_)) => "finish ok".into(),
            Request::Finish(Err(error)) => format!("finish {:?}", error.code),
            other => format!("{other:?}").to_lowercase(),
        })
        .collect()
}

fn run(
    mut opening: Opening,
    first: Request,
    replies: Vec<Reply>,
) -> (Vec<String>, Result<Done, AdapterError>) {
    let mut seen = vec![];
    let mut request = first;
    let mut replies = replies.into_iter();
    loop {
        if let Request::Finish(done) = request {
            seen.push(format!(
                "finish {}",
                if done.is_ok() { "ok" } else { "err" }
            ));
            return (seen, done);
        }
        seen.push(names(&[&request]).remove(0));
        let reply = replies.next().expect("a scripted reply");
        request = opening.step(reply);
    }
}

fn restore(replies: Vec<Reply>) -> (Vec<String>, Result<Done, AdapterError>) {
    let (opening, first) = Opening::restoring(Some(TOKEN));
    run(opening, first, replies)
}

#[test]
fn every_step_order_is_legal_only_by_the_table() {
    let steps = [
        Step::Create,
        Step::Select,
        Step::Start,
        Step::Connect,
        Step::Notify,
        Step::Close,
    ];
    let allowed = |phase: Phase, proven: bool| -> Vec<(Step, Phase)> {
        let mut rows = match phase {
            Phase::Idle => vec![(Step::Create, Phase::Created)],
            Phase::Created => vec![(Step::Select, Phase::Selected)],
            Phase::Selected if proven => vec![(Step::Start, Phase::Started)],
            Phase::Started => vec![
                (Step::Connect, Phase::Connected),
                (Step::Notify, Phase::Started),
            ],
            _ => vec![],
        };
        rows.push((Step::Close, Phase::Closed));
        rows
    };
    let mut explored = 0;
    for proven in [false, true] {
        let mut frontier = vec![(Phase::Idle, 0)];
        while let Some((phase, depth)) = frontier.pop() {
            for step in steps {
                explored += 1;
                let got = phase.after(step, proven);
                match allowed(phase, proven).into_iter().find(|(s, _)| *s == step) {
                    Some((_, next)) => {
                        assert_eq!(got, Ok(next));
                        if depth < 7 && next != phase {
                            frontier.push((next, depth + 1));
                        }
                    }
                    None => {
                        let late = phase == Phase::Connected && step == Step::Notify;
                        let unproven = phase == Phase::Selected && step == Step::Start;
                        let err = got.expect_err("an illegal step");
                        assert_eq!(err == Violation::NotifyAfterConnect, late);
                        assert_eq!(err == Violation::StartWithoutGrant, unproven);
                    }
                }
            }
        }
    }
    assert!(explored > 50);
}

#[test]
fn no_stored_token_finishes_with_a_refusal_before_any_request() {
    let (_, first) = Opening::restoring(None);
    let Request::Finish(Err(error)) = first else {
        panic!("expected a refusal")
    };
    assert_eq!(error.code, ErrorCode::PermDenied);
    assert!(error.suggestion.unwrap().contains("permissions --request"));
}

#[test]
fn a_foreign_token_finishes_before_any_request() {
    assert!(matches!(
        Opening::restoring(Some("a/../b")).1,
        Request::Finish(Err(_))
    ));
}

#[test]
fn a_token_the_store_lacks_refuses_before_create() {
    let (seen, done) = restore(vec![Reply::Looked(false)]);
    assert_eq!(seen, ["lookup", "finish err"]);
    assert!(
        done.expect_err("a refusal")
            .suggestion
            .unwrap()
            .contains("permissions --request")
    );
}

#[test]
fn a_proven_restore_walks_the_portal_in_order() {
    let replies = vec![
        Reply::Looked(true),
        Reply::Created,
        Reply::Selected,
        granted(WANTED),
        Reply::Connected,
    ];
    let (seen, done) = restore(replies);
    assert_eq!(
        seen,
        [
            "lookup",
            "create",
            "select 3 Some(\"tok_1\")",
            "start { restore: true }",
            "connect",
            "finish ok",
        ]
    );
    assert_eq!(
        done.unwrap(),
        Done::Opened {
            granted: WANTED,
            token: Some(TOKEN.into())
        }
    );
}

#[test]
fn a_refused_or_empty_grant_closes_the_session_and_never_connects() {
    for answer in [Reply::Started(StartAnswer::Refused { code: 1 }), granted(0)] {
        let replies = vec![
            Reply::Looked(true),
            Reply::Created,
            Reply::Selected,
            answer,
            Reply::Closed,
        ];
        let (seen, done) = restore(replies);
        assert!(!seen.contains(&"connect".to_owned()));
        assert_eq!(seen[seen.len() - 2], "close");
        assert_eq!(done.expect_err("refused").code, ErrorCode::PermDenied);
    }
}

#[test]
fn a_consent_closed_without_an_answer_is_unconfirmed() {
    let (opening, first) = Opening::consenting();
    let replies = vec![
        Reply::Created,
        Reply::Selected,
        Reply::Started(StartAnswer::Unanswered),
        Reply::Closed,
    ];
    let (seen, done) = run(opening, first, replies);
    assert_eq!(seen[1], "select 3 None");
    assert_eq!(seen[2], "start { restore: false }");
    let error = done.expect_err("a timeout");
    assert_eq!(error.code, ErrorCode::Timeout);
    assert_eq!(error.details.unwrap()["cancellation"], "unconfirmed");
}

#[test]
fn a_portal_fault_after_create_closes_the_session() {
    let fault = Reply::Fault(AdapterError::internal("bus gone"));
    let (seen, done) = restore(vec![
        Reply::Looked(true),
        Reply::Created,
        fault,
        Reply::Closed,
    ]);
    assert_eq!(seen.last().unwrap(), "finish err");
    assert!(seen.contains(&"close".to_owned()));
    assert!(done.is_err());
}

fn press(
    delivery: &mut Delivery,
    input: Emit,
    replies: Vec<Reply>,
) -> (Vec<String>, Result<Done, AdapterError>) {
    let mut seen = vec![];
    let mut request = delivery.send(input);
    let mut replies = replies.into_iter();
    loop {
        if let Request::Finish(done) = request {
            return (seen, done);
        }
        seen.push(format!("{request:?}"));
        request = delivery.step(replies.next().expect("a scripted reply"));
    }
}

fn key(code: u32, down: bool) -> Emit {
    Emit::Key { code, down }
}

fn ready() -> Reply {
    Reply::Events(vec![LinkEvent::Resumed(CAP_ALL)])
}

#[test]
fn a_press_and_release_poll_then_emit_and_leave_nothing_held() {
    let mut delivery = Delivery::new(WANTED);
    let (seen, done) = press(&mut delivery, key(30, true), vec![ready(), Reply::Emitted]);
    assert_eq!(
        seen,
        [
            "Poll { blocking: true }",
            "Emit(Key { code: 30, down: true })"
        ]
    );
    done.unwrap();
    assert!(!delivery.held().is_empty());
    let (seen, _) = press(
        &mut delivery,
        key(30, false),
        vec![Reply::Events(vec![]), Reply::Emitted],
    );
    assert_eq!(seen[0], "Poll { blocking: false }");
    assert!(delivery.held().is_empty());
}

#[test]
fn a_grant_without_the_pointer_refuses_pointer_input_and_allows_keys() {
    let mut delivery = Delivery::new(KEYBOARD);
    let (seen, done) = press(
        &mut delivery,
        Emit::Button {
            code: 272,
            down: true,
        },
        vec![],
    );
    assert!(seen.is_empty());
    assert_eq!(done.expect_err("refused").code, ErrorCode::PermDenied);
    press(&mut delivery, key(30, true), vec![ready(), Reply::Emitted])
        .1
        .unwrap();
}

#[test]
fn a_disconnect_between_press_and_release_is_uncertain_and_closes() {
    let mut delivery = Delivery::new(WANTED);
    press(&mut delivery, key(30, true), vec![ready(), Reply::Emitted])
        .1
        .unwrap();
    let lost = Reply::Events(vec![LinkEvent::Disconnected]);
    let (seen, done) = press(&mut delivery, key(30, false), vec![lost, Reply::Closed]);
    assert_eq!(seen.last().unwrap(), "Close");
    let error = done.expect_err("a loss");
    assert_eq!(
        error.disposition.delivery(),
        DeliveryDisposition::DeliveryUncertain
    );
    assert_eq!(
        error.details.unwrap()["held"]["keys"],
        serde_json::json!([30])
    );
    assert!(delivery.closed());
}

#[test]
fn a_failed_release_write_is_uncertain_and_keeps_the_held_record() {
    let mut delivery = Delivery::new(WANTED);
    press(&mut delivery, key(30, true), vec![ready(), Reply::Emitted])
        .1
        .unwrap();
    let fault = Reply::LinkFault("broken pipe".into());
    let (_, done) = press(
        &mut delivery,
        key(30, false),
        vec![Reply::Events(vec![]), fault, Reply::Closed],
    );
    assert_eq!(
        done.expect_err("a loss").disposition.delivery(),
        DeliveryDisposition::DeliveryUncertain
    );
    assert!(!delivery.held().is_empty());
}

#[test]
fn a_disconnect_with_nothing_held_is_not_delivered() {
    let mut delivery = Delivery::new(WANTED);
    let lost = Reply::Events(vec![LinkEvent::Disconnected]);
    let (_, done) = press(&mut delivery, key(30, true), vec![lost, Reply::Closed]);
    assert_eq!(
        done.expect_err("a loss").disposition.delivery(),
        DeliveryDisposition::NotDelivered
    );
}

#[test]
fn a_device_that_pauses_while_a_key_is_held_is_a_loss() {
    let mut delivery = Delivery::new(WANTED);
    press(&mut delivery, key(30, true), vec![ready(), Reply::Emitted])
        .1
        .unwrap();
    let paused = Reply::Events(vec![LinkEvent::Paused(KEYBOARD)]);
    let (_, done) = press(&mut delivery, key(30, false), vec![paused, Reply::Closed]);
    assert_eq!(
        done.expect_err("a loss").disposition.delivery(),
        DeliveryDisposition::DeliveryUncertain
    );
}

#[test]
fn a_paused_device_with_nothing_held_waits_then_expires_not_delivered() {
    let mut delivery = Delivery::new(WANTED);
    press(&mut delivery, key(30, true), vec![ready(), Reply::Emitted])
        .1
        .unwrap();
    press(
        &mut delivery,
        key(30, false),
        vec![Reply::Events(vec![]), Reply::Emitted],
    )
    .1
    .unwrap();
    let paused = Reply::Events(vec![LinkEvent::Paused(KEYBOARD)]);
    let expired = Reply::Expired(
        AdapterError::new(ErrorCode::Timeout, "expired")
            .with_disposition(agent_desktop_core::DeliverySemantics::not_delivered()),
    );
    let (seen, done) = press(&mut delivery, key(31, true), vec![paused, expired]);
    assert!(seen.iter().all(|line| !line.starts_with("Emit")));
    assert_eq!(done.expect_err("expired").code, ErrorCode::Timeout);
}

#[test]
fn a_missing_runtime_directory_or_token_file_refuses_before_any_portal_call() {
    use super::super::eis_wire::stored_token;
    let empty = ScratchDir::new("ad-no-token");
    for dir in [None, Some(empty.path())] {
        let error = stored_token(dir).expect_err("a refusal");
        assert_eq!(error.code, ErrorCode::PermDenied);
        assert_eq!(error.details.unwrap()["portal_started"], false);
    }
    let _ = std::fs::remove_dir_all(&empty);
}
