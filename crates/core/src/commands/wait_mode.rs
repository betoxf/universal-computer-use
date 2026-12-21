use crate::{
    AppError,
    commands::{
        wait::WaitArgs,
        wait_mode_options::{WaitKind, reject_foreign_options, select_wait_kind},
        wait_predicate,
        wait_surface::SurfaceWait,
    },
    refs::validate_ref_id,
};

pub(crate) enum WaitMode {
    Sleep(u64),
    Element {
        ref_id: String,
        predicate: wait_predicate::ElementPredicate,
    },
    Window {
        title: String,
        app: Option<String>,
    },
    Text {
        text: String,
        count: Option<usize>,
        app: Option<String>,
        window_id: Option<String>,
    },
    Menu {
        app: Option<String>,
        window_id: Option<String>,
        open: bool,
    },
    Notification {
        app: Option<String>,
        text: Option<String>,
    },
    Surface {
        app: Option<String>,
        window_id: Option<String>,
        kind: Option<crate::SnapshotSurface>,
    },
    Event {
        event: String,
        app: Option<String>,
        window_id: Option<String>,
        window_title: Option<String>,
    },
}

impl WaitMode {
    pub(crate) fn from_args(args: WaitArgs) -> Result<Self, AppError> {
        let kind = select_wait_kind(&args)?;
        reject_foreign_options(&args, kind)?;
        match kind {
            WaitKind::Sleep => Ok(Self::Sleep(args.mode.ms.unwrap_or_default())),
            WaitKind::Element => element_mode(args),
            WaitKind::Window => Ok(Self::Window {
                title: args.mode.window.unwrap_or_default(),
                app: args.app,
            }),
            WaitKind::Text => Ok(Self::Text {
                text: args.mode.text.unwrap_or_default(),
                count: args.predicate.count,
                app: args.app,
                window_id: args.mode.window_id,
            }),
            WaitKind::Menu => Ok(Self::Menu {
                open: !matches!(args.mode.surface, Some(SurfaceWait::MenuClosed)),
                app: args.app,
                window_id: args.mode.window_id,
            }),
            WaitKind::Notification => Ok(Self::Notification {
                app: args.app,
                text: args.mode.text,
            }),
            WaitKind::Surface => Ok(Self::Surface {
                kind: match args.mode.surface {
                    Some(SurfaceWait::Open(kind)) => kind,
                    _ => None,
                },
                app: args.app,
                window_id: args.mode.window_id,
            }),
            WaitKind::Event => event_mode(args),
        }
    }

    #[cfg(test)]
    pub(crate) fn kind(&self) -> WaitKind {
        match self {
            Self::Sleep(_) => WaitKind::Sleep,
            Self::Element { .. } => WaitKind::Element,
            Self::Window { .. } => WaitKind::Window,
            Self::Text { .. } => WaitKind::Text,
            Self::Menu { .. } => WaitKind::Menu,
            Self::Notification { .. } => WaitKind::Notification,
            Self::Surface { .. } => WaitKind::Surface,
            Self::Event { .. } => WaitKind::Event,
        }
    }
}

impl WaitArgs {
    /// Refuses arguments that do not name exactly one wait mode with only
    /// the options that mode owns, before any platform state is read.
    pub fn validate_mode(&self) -> Result<(), AppError> {
        WaitMode::from_args(self.clone()).map(|_| ())
    }

    /// Whether this wait reads the accessibility tree or platform state.
    pub fn needs_accessibility(&self) -> bool {
        !matches!(WaitMode::from_args(self.clone()), Ok(WaitMode::Sleep(_)))
    }
}

fn element_mode(args: WaitArgs) -> Result<WaitMode, AppError> {
    let ref_id = args.mode.element.unwrap_or_default();
    validate_ref_id(&ref_id)?;
    let predicate = wait_predicate::ElementPredicate::parse(
        args.predicate.predicate.as_deref(),
        args.predicate.value,
        args.predicate.action.as_deref(),
    )?;
    Ok(WaitMode::Element { ref_id, predicate })
}

fn event_mode(args: WaitArgs) -> Result<WaitMode, AppError> {
    validate_event_filters(&args)?;
    Ok(WaitMode::Event {
        event: args.mode.event.unwrap_or_default(),
        app: args.app,
        window_id: args.mode.window_id,
        window_title: args.mode.window,
    })
}

pub(crate) fn ambiguous_wait_mode() -> AppError {
    AppError::invalid_input_with_suggestion(
        "wait accepts exactly one mode",
        "Use one of: ms, --element, --window, --text, --menu, --menu-closed, --notification, --surface, or --event.",
    )
}

fn validate_event_filters(args: &WaitArgs) -> Result<(), AppError> {
    let Some(token) = args.mode.event.as_deref() else {
        return Ok(());
    };
    let event = crate::commands::wait_event::parse_event_kind(token)?;
    let has_window_filter = args.mode.window.is_some() || args.mode.window_id.is_some();
    let supports_window_filter = matches!(
        &event,
        crate::EventKind::WindowOpened
            | crate::EventKind::WindowClosed
            | crate::EventKind::FocusChangedWindow
    );
    if has_window_filter && !supports_window_filter {
        return Err(AppError::invalid_input_with_suggestion(
            format!("--event {token} does not carry window identity"),
            "Remove --window and --window-id, or choose a window lifecycle event.",
        ));
    }
    let is_surface = matches!(
        &event,
        crate::EventKind::SurfaceAppeared { .. } | crate::EventKind::SurfaceDismissed { .. }
    );
    if is_surface && args.app.is_none() {
        return Err(AppError::invalid_input_with_suggestion(
            format!("--event {token} requires --app"),
            "Add --app <name> so the adapter can inspect that application's surfaces.",
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "wait_mode_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "wait_mode_exhaustive_tests.rs"]
mod exhaustive_tests;
