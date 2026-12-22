use agent_desktop_core::{
    AdapterError, Deadline, DeliverySemantics, InteractionPolicy, KeyCombo, ProcessIdentity,
};

const CLEANUP_TIMEOUT_MS: u64 = 2_000;

pub(crate) fn close_session<T>(
    session: NcSession,
    result: Result<T, AdapterError>,
    delivered_floor: impl FnOnce(&T) -> DeliverySemantics,
) -> Result<T, AdapterError> {
    DeliverySemantics::merge_session_cleanup(result, session.close(), delivered_floor)
}

pub(crate) struct NcSession {
    pid: i32,
    close_pending: bool,
    previous_app: Option<ProcessIdentity>,
    cleanup_on_drop: bool,
}

struct NcSessionOps<Open, WaitUntilReady, Close, Reactivate>
where
    Open: FnMut(Deadline) -> Result<(), AdapterError>,
    WaitUntilReady: FnMut(Deadline) -> Result<i32, AdapterError>,
    Close: FnMut(Deadline) -> Result<(), AdapterError>,
    Reactivate: FnMut(&ProcessIdentity, Deadline) -> Result<(), AdapterError>,
{
    open: Open,
    wait_until_ready: WaitUntilReady,
    close: Close,
    reactivate: Reactivate,
}

impl NcSession {
    pub(crate) fn open(
        policy: InteractionPolicy,
        deadline: Deadline,
    ) -> Result<Self, AdapterError> {
        if let Some(pid) = crate::tree::notification_center::is_open(deadline)? {
            return Ok(Self {
                pid,
                close_pending: false,
                previous_app: None,
                cleanup_on_drop: true,
            });
        }
        if !policy.is_headed() {
            return Err(crate::tree::notification_center::closed_center_policy_error(policy));
        }
        let previous_app = frontmost_app(deadline)?;
        Self::open_with(
            previous_app,
            deadline,
            NcSessionOps {
                open: move |deadline| {
                    crate::tree::notification_center::trigger_clock(policy, deadline)
                },
                wait_until_ready,
                close: close_nc,
                reactivate: reactivate_app,
            },
        )
    }

    fn open_with<Open, WaitUntilReady, Close, Reactivate>(
        previous_app: Option<ProcessIdentity>,
        deadline: Deadline,
        mut ops: NcSessionOps<Open, WaitUntilReady, Close, Reactivate>,
    ) -> Result<Self, AdapterError>
    where
        Open: FnMut(Deadline) -> Result<(), AdapterError>,
        WaitUntilReady: FnMut(Deadline) -> Result<i32, AdapterError>,
        Close: FnMut(Deadline) -> Result<(), AdapterError>,
        Reactivate: FnMut(&ProcessIdentity, Deadline) -> Result<(), AdapterError>,
    {
        let mut session = Self {
            pid: 0,
            close_pending: true,
            previous_app,
            cleanup_on_drop: true,
        };
        let result = (ops.open)(deadline).and_then(|()| (ops.wait_until_ready)(deadline));
        match result {
            Ok(pid) => {
                session.pid = pid;
                Ok(session)
            }
            Err(error) => {
                let cleanup = session.cleanup_with(ops.close, ops.reactivate);
                DeliverySemantics::merge_session_cleanup(Err(error), cleanup, |_: &Self| {
                    DeliverySemantics::unknown()
                })
            }
        }
    }

    pub(crate) fn pid(&self) -> i32 {
        self.pid
    }

    pub(crate) fn close(mut self) -> Result<(), AdapterError> {
        self.close_with(close_nc, reactivate_app)
    }

    fn close_with(
        &mut self,
        mut close: impl FnMut(Deadline) -> Result<(), AdapterError>,
        mut reactivate: impl FnMut(&ProcessIdentity, Deadline) -> Result<(), AdapterError>,
    ) -> Result<(), AdapterError> {
        let first = self.cleanup_with(&mut close, &mut reactivate);
        let result = if first.is_err() && self.has_pending_cleanup() {
            self.cleanup_with(close, reactivate)
        } else {
            first
        };
        self.cleanup_on_drop = false;
        result
    }

    fn cleanup_with(
        &mut self,
        mut close: impl FnMut(Deadline) -> Result<(), AdapterError>,
        mut reactivate: impl FnMut(&ProcessIdentity, Deadline) -> Result<(), AdapterError>,
    ) -> Result<(), AdapterError> {
        let close_result = if self.close_pending {
            close(Deadline::detached_after(CLEANUP_TIMEOUT_MS)?)
                .inspect(|()| self.close_pending = false)
        } else {
            Ok(())
        };
        let restore_result = if let Some(app) = self.previous_app.as_ref() {
            reactivate(app, Deadline::detached_after(CLEANUP_TIMEOUT_MS)?)
                .inspect(|()| self.previous_app = None)
        } else {
            Ok(())
        };
        merge_cleanup_results(close_result, restore_result)
    }

    fn has_pending_cleanup(&self) -> bool {
        self.close_pending || self.previous_app.is_some()
    }
}

impl Drop for NcSession {
    fn drop(&mut self) {
        if !self.cleanup_on_drop {
            return;
        }
        if let Err(error) = self.cleanup_with(close_nc, reactivate_app) {
            tracing::warn!(%error, "Notification Center cleanup retry failed in Drop");
        }
    }
}

#[cfg(target_os = "macos")]
fn frontmost_app(deadline: Deadline) -> Result<Option<ProcessIdentity>, AdapterError> {
    let snapshot = crate::system::app::workspace_apps::window_owner_snapshot_until(
        deadline.capped(std::time::Duration::from_secs(2)),
    )?;
    let Some(owner) = snapshot.frontmost() else {
        return Ok(None);
    };
    let Some(instance) = crate::system::process::process_identity::token_for_pid(owner.pid)? else {
        return Ok(None);
    };
    Ok(Some(ProcessIdentity::new(
        crate::system::process::process_identity::from_pid_t(owner.pid)?,
        instance,
    )))
}

#[cfg(target_os = "macos")]
fn reactivate_app(app: &ProcessIdentity, deadline: Deadline) -> Result<(), AdapterError> {
    let pid = crate::system::process::process_identity::to_pid_t(app.pid)?;
    if !crate::system::process::process_identity::matches_instance(pid, &app.instance)? {
        return Ok(());
    }
    crate::system::focus::ensure_app_focused(pid, deadline)
}

fn merge_cleanup_results(
    close: Result<(), AdapterError>,
    restore: Result<(), AdapterError>,
) -> Result<(), AdapterError> {
    match (close, restore) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
        (Err(error), Err(restore_error)) => {
            tracing::warn!(error = %restore_error, "focus restoration also failed during Notification Center cleanup");
            Err(error)
        }
    }
}

#[cfg(target_os = "macos")]
fn close_nc(deadline: Deadline) -> Result<(), AdapterError> {
    use crate::input::keyboard;

    if crate::tree::notification_center::is_open(deadline)?.is_none() {
        return Ok(());
    }
    let combo = KeyCombo {
        key: "escape".into(),
        modifiers: vec![],
    };
    keyboard::synthesize_key(&combo, None, deadline)?;
    std::thread::sleep(std::time::Duration::from_millis(300));
    Ok(())
}

#[cfg(target_os = "macos")]
fn wait_until_ready(deadline: Deadline) -> Result<i32, AdapterError> {
    let window = crate::tree::notification_center::wait_until_open(deadline)?;
    crate::system::process::process_identity::to_pid_t(window.pid)
}

#[cfg(all(test, target_os = "macos"))]
#[path = "nc_session_tests.rs"]
mod tests;
