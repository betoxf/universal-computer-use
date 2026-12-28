use std::{thread::sleep, time::Duration};

use crate::tree::test_support::helpers::p2p_pair;
use agent_desktop_core::{Deadline, ErrorCode, SignalFilter};

#[test]
fn a_spent_deadline_is_a_timeout_before_the_bus_is_touched() {
    use futures_util::StreamExt;
    let (client, server) = p2p_pair(|builder| builder);
    let mut stream = zbus::MessageStream::from(&server);
    let bus = crate::system::bus::tests::connected(client);
    let spent = Deadline::after(1).expect("deadline");
    sleep(Duration::from_millis(5));
    let error = super::super::capture(&bus, &SignalFilter::default(), spent).expect_err("error");
    assert_eq!(error.code, ErrorCode::Timeout);
    let heard = zbus::block_on(futures_lite::future::or(
        async { stream.next().await.is_some() },
        async {
            async_io::Timer::after(Duration::from_millis(200)).await;
            false
        },
    ));
    assert!(!heard, "a spent deadline must not put a message on the bus");
}
