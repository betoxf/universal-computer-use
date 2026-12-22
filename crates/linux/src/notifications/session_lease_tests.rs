use agent_desktop_core::{Deadline, InteractionPolicy, acquire_unix_interaction_lease};

use super::Session;
use crate::notifications::peer::Rig;
use crate::notifications::stage::{log, reading, spec};

#[test]
fn notification_cleanup_retains_the_input_workers_interaction_lease() {
    let rig = Rig::new(&log(), vec![reading(&[spec("Mail", "message")])]);
    let mut shell = rig.shell();
    let close = std::mem::replace(&mut shell.close, Box::new(|_| Ok(())));
    shell.close = Box::new(move |lease| {
        let _retained = lease.duplicate_inheritable_fd()?;
        close(lease)
    });
    let lease = acquire_unix_interaction_lease(
        Deadline::after(30_000).unwrap(),
        &crate::system::interaction::interaction_lease::lock_root()
            .expect("the interaction lock root resolves"),
    )
    .unwrap();
    let session = Session::open(&shell, InteractionPolicy::headed(), &lease).unwrap();
    session.finish(Ok(())).expect("owned popup restored");
    assert!(!rig.showing.get());
}
