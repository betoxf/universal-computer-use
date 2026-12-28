use agent_desktop_core::ClipboardContent;

use super::*;
use crate::input::clipboard::payload::payload_of;
use crate::input::clipboard::x11_read::Fault;

const WINDOW: u32 = 77;

struct Server {
    owner: Option<u32>,
    offered: Vec<String>,
    bytes: Result<Option<Vec<u8>>, Fault>,
}

impl SelectionServer for Server {
    fn owner(&self, _display: &str, _deadline: Deadline) -> Result<Option<u32>, Fault> {
        Ok(self.owner)
    }

    fn targets(&self, _display: &str, _deadline: Deadline) -> Result<Vec<String>, Fault> {
        Ok(self.offered.clone())
    }

    fn bytes(
        &self,
        _display: &str,
        _target: &str,
        _deadline: Deadline,
    ) -> Result<Option<Vec<u8>>, Fault> {
        self.bytes.clone()
    }

    fn release(&self, _display: &str, _deadline: Deadline) -> Result<(), Fault> {
        Ok(())
    }
}

fn payload() -> Payload {
    payload_of(&ClipboardContent::Text("hello".into())).expect("a payload")
}

fn serving(payload: &Payload) -> Server {
    Server {
        owner: Some(WINDOW),
        offered: payload.targets.iter().map(|t| t.name.clone()).collect(),
        bytes: Ok(Some(payload.targets[0].bytes.clone())),
    }
}

fn record() -> OwnerRecord {
    OwnerRecord {
        pid: 1,
        start_ticks: 1,
        display: "_77".into(),
        window: WINDOW,
        nonce: "abcdefgh".into(),
    }
}

fn deadline() -> Deadline {
    Deadline::after(5_000).expect("a deadline")
}

fn advance(server: &Server, payload: &Payload) -> Claim {
    Claim::Attempted
        .recorded(&Handshake::Ready(record()))
        .observe_formats(server, ":77", payload, deadline())
        .observe_bytes(server, ":77", payload, deadline())
}

#[test]
fn an_owner_seen_serving_its_formats_and_bytes_is_observed() {
    let payload = payload();
    assert_eq!(advance(&serving(&payload), &payload), Claim::BytesObserved);
}

#[test]
fn a_helper_that_ends_without_a_record_leaves_the_claim_unknown() {
    let payload = payload();
    let server = serving(&payload);
    for handshake in [
        Handshake::Exited("gone".into()),
        Handshake::Failed("refused".into()),
        Handshake::TimedOut,
    ] {
        let claim = Claim::Attempted
            .recorded(&handshake)
            .observe_formats(&server, ":77", &payload, deadline())
            .observe_bytes(&server, ":77", &payload, deadline());
        assert_eq!(claim, Claim::Unknown);
    }
}

#[test]
fn a_competing_owner_before_the_format_check_is_unknown() {
    let payload = payload();
    let mut server = serving(&payload);
    server.owner = Some(WINDOW + 1);
    assert_eq!(advance(&server, &payload), Claim::Unknown);
}

#[test]
fn a_missing_format_is_unknown() {
    let payload = payload();
    let mut server = serving(&payload);
    server.offered.pop();
    assert_eq!(advance(&server, &payload), Claim::Unknown);
}

#[test]
fn other_bytes_or_unreadable_bytes_are_unknown() {
    let payload = payload();
    let mut server = serving(&payload);
    server.bytes = Ok(Some(b"other".to_vec()));
    assert_eq!(advance(&server, &payload), Claim::Unknown);
    server.bytes = Ok(None);
    assert_eq!(advance(&server, &payload), Claim::Unknown);
    server.bytes = Err(Fault::Timeout);
    assert_eq!(advance(&server, &payload), Claim::Unknown);
}

#[test]
fn an_unknown_claim_never_recovers() {
    let payload = payload();
    let server = serving(&payload);
    let claim = Claim::Unknown
        .observe_formats(&server, ":77", &payload, deadline())
        .observe_bytes(&server, ":77", &payload, deadline());
    assert_eq!(claim, Claim::Unknown);
}
