//! A pattern press that cannot hold the caller behind a modal dialog.
//!
//! A provider runs the press handler inside the `Invoke` or `DoDefaultAction` call, so a control
//! that opens a modal dialog keeps the call open until the dialog closes. The
//! call goes out on a worker and the caller watches two facts: the call
//! returned, or the target process showed a new top-level window. A new
//! window while the call is still open is a delivered press with no read-back;
//! an expired deadline with neither is the uncertain timeout the call itself
//! would have reported.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InvokePhase {
    Dispatched,
    Completed,
    ModalOpen,
    Uncertain,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InvokeEvent {
    Returned,
    WindowAppeared,
    DeadlineExpired,
    Tick,
}

impl InvokePhase {
    pub(crate) fn is_terminal(self) -> bool {
        self != Self::Dispatched
    }
}

/// The one transition function. A terminal phase absorbs every event, so a
/// late `Returned` after a modal was seen never rewrites what was reported.
pub(crate) fn advance(phase: InvokePhase, event: InvokeEvent) -> InvokePhase {
    match (phase, event) {
        (InvokePhase::Dispatched, InvokeEvent::Returned) => InvokePhase::Completed,
        (InvokePhase::Dispatched, InvokeEvent::WindowAppeared) => InvokePhase::ModalOpen,
        (InvokePhase::Dispatched, InvokeEvent::DeadlineExpired) => InvokePhase::Uncertain,
        (InvokePhase::Dispatched, InvokeEvent::Tick) => InvokePhase::Dispatched,
        (terminal, _) => terminal,
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use super::{InvokeEvent, InvokePhase, advance};
    use crate::actions::chain::{INVOKE_LABEL, LEGACY_LABEL, Press};
    use crate::actions::mutation::{classify_success, classify_write, classify_write_failure};
    use crate::system::runtime::hresult::UIA_E_TIMEOUT;
    use crate::system::window::window_enum::enumerate_handles;
    use crate::tree::automation::{UiaFailure, failure_of};
    use crate::tree::element::UIAElement;
    use agent_desktop_core::{AdapterError, Deadline, DeliveryOutcome, DeliverySemantics};
    use std::collections::HashSet;
    use std::sync::mpsc::{RecvTimeoutError, sync_channel};
    use std::time::Duration;
    use uiautomation::patterns::{UIInvokePattern, UILegacyIAccessiblePattern};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindowVisible};

    const WATCH_SLICE: Duration = Duration::from_millis(40);

    /// A pattern call that moves to the worker thread.
    ///
    /// The pattern was obtained inside the process-wide multithreaded
    /// apartment, whose interfaces are callable from any member thread, and
    /// the worker is the only user after the move.
    struct MtaCall(Box<dyn FnOnce() -> Result<(), uiautomation::Error>>);

    unsafe impl Send for MtaCall {}

    fn visible_windows_of(pid: u32) -> Result<HashSet<isize>, AdapterError> {
        let mut found = HashSet::new();
        enumerate_handles(|window| {
            let mut owner = 0_u32;
            unsafe { GetWindowThreadProcessId(window, &mut owner) };
            if owner == pid && unsafe { IsWindowVisible(window) } != 0 {
                found.insert(window as isize);
            }
            true
        })?;
        Ok(found)
    }

    pub(crate) fn invoke_bounded(
        element: &UIAElement,
        deadline: Deadline,
    ) -> Result<DeliveryOutcome, AdapterError> {
        match element.0.get_pattern::<UIInvokePattern>() {
            Ok(pattern) => dispatch_bounded(
                element,
                deadline,
                Press::Invoke,
                MtaCall(Box::new(move || pattern.invoke())),
            ),
            Err(error) => classify_write("get_pattern", INVOKE_LABEL, &error)
                .map(|delivered| DeliveryOutcome::from_delivery(delivered, false)),
        }
    }

    pub(crate) fn default_action_bounded(
        element: &UIAElement,
        deadline: Deadline,
    ) -> Result<DeliveryOutcome, AdapterError> {
        match element.0.get_pattern::<UILegacyIAccessiblePattern>() {
            Ok(pattern) => dispatch_bounded(
                element,
                deadline,
                Press::LegacyDefaultAction,
                MtaCall(Box::new(move || pattern.do_default_action())),
            ),
            Err(error) => classify_write("get_pattern", LEGACY_LABEL, &error)
                .map(|delivered| DeliveryOutcome::from_delivery(delivered, false)),
        }
    }

    fn dispatch_bounded(
        element: &UIAElement,
        deadline: Deadline,
        press: Press,
        call: MtaCall,
    ) -> Result<DeliveryOutcome, AdapterError> {
        let pid = element.0.get_process_id().ok();
        let before = match pid {
            Some(pid) => visible_windows_of(pid)?,
            None => HashSet::new(),
        };
        let (sender, receiver) = sync_channel(1);
        let spawned = std::thread::Builder::new()
            .name("agent-desktop-press".into())
            .spawn(move || {
                let call = call;
                let _ = sender.send((call.0)());
            });
        if let Err(error) = spawned {
            return Err(AdapterError::internal(format!(
                "Could not start the press worker: {error}"
            ))
            .with_disposition(DeliverySemantics::not_delivered()));
        }
        let mut phase = InvokePhase::Dispatched;
        let mut returned = None;
        while !phase.is_terminal() {
            let event = match receiver.recv_timeout(deadline.remaining().min(WATCH_SLICE)) {
                Ok(result) => {
                    returned = Some(result);
                    InvokeEvent::Returned
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(
                        AdapterError::internal("The press worker ended without a result")
                            .with_disposition(DeliverySemantics::uncertain()),
                    );
                }
                Err(RecvTimeoutError::Timeout) => {
                    if pid.is_some_and(|pid| {
                        visible_windows_of(pid).is_ok_and(|now| !now.is_subset(&before))
                    }) {
                        InvokeEvent::WindowAppeared
                    } else if deadline.is_expired() {
                        InvokeEvent::DeadlineExpired
                    } else {
                        InvokeEvent::Tick
                    }
                }
            };
            phase = advance(phase, event);
        }
        match (phase, returned) {
            (InvokePhase::Completed, Some(Ok(()))) => {
                Ok(DeliveryOutcome::from_delivery(classify_success()?, false))
            }
            (InvokePhase::Completed, Some(Err(error))) => Ok(DeliveryOutcome::from_delivery(
                press.classify(failure_of(&error), press.element_enabled(element))?,
                false,
            )),
            (InvokePhase::ModalOpen, _) => Ok(DeliveryOutcome::from_delivery(true, true)),
            _ => classify_write_failure(
                press.operation(),
                press.api(),
                UiaFailure::Hresult(UIA_E_TIMEOUT),
            )
            .map(|delivered| DeliveryOutcome::from_delivery(delivered, false)),
        }
    }
}

#[cfg(target_os = "windows")]
pub(crate) use imp::{default_action_bounded, invoke_bounded};

#[cfg(test)]
#[path = "invoke_dispatch_tests.rs"]
mod tests;
