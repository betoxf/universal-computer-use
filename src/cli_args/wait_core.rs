use agent_desktop_core::{
    AppError,
    commands::{wait as wait_command, wait_surface::SurfaceWait},
};

use super::system::WaitArgs;

const DEFAULT_WAIT_TIMEOUT_MS: u64 = 30_000;

impl WaitArgs {
    pub(crate) fn to_core(&self) -> Result<wait_command::WaitArgs, AppError> {
        if self.mode.ms.is_some() && self.timeout.is_some() {
            return Err(AppError::invalid_input_with_suggestion(
                "--timeout is not valid with a duration wait, which ends after its duration",
                "Remove --timeout, or use another wait mode.",
            ));
        }
        Ok(wait_command::WaitArgs {
            mode: wait_command::WaitModeArgs {
                ms: self.mode.ms,
                element: self.mode.element.clone(),
                window: self.mode.window.clone(),
                text: self.mode.text.clone(),
                surface: SurfaceWait::from_flags(
                    self.mode.menu,
                    self.mode.menu_closed,
                    self.mode.notification,
                    self.event.surface.as_deref(),
                )?,
                event: self.event.event.clone(),
                window_id: self.event.window_id.clone(),
            },
            predicate: wait_command::WaitPredicateArgs {
                predicate: self.predicate.predicate.clone(),
                value: self.predicate.value.clone(),
                action: self.predicate.action.clone(),
                count: self.predicate.count,
            },
            timeout_ms: self.timeout.unwrap_or(DEFAULT_WAIT_TIMEOUT_MS),
            app: self.app.clone(),
        })
    }
}
