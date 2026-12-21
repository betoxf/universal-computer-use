use crate::{AppError, commands::wait::WaitArgs, commands::wait_surface::SurfaceWait};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WaitKind {
    Sleep,
    Element,
    Window,
    Text,
    Menu,
    Notification,
    Surface,
    Event,
}

impl WaitKind {
    fn flag(self) -> &'static str {
        match self {
            Self::Sleep => "a duration",
            Self::Element => "--element",
            Self::Window => "--window",
            Self::Text => "--text",
            Self::Menu => "--menu or --menu-closed",
            Self::Notification => "--notification",
            Self::Surface => "--surface",
            Self::Event => "--event",
        }
    }
}

struct OwnedOption {
    flag: &'static str,
    present: bool,
    owners: &'static [WaitKind],
}

/// Picks the one mode the arguments name. `--window` beside `--event` narrows
/// the event wait and `--text` beside `--notification` filters it, so neither
/// names a second mode.
pub(crate) fn select_wait_kind(args: &WaitArgs) -> Result<WaitKind, AppError> {
    let notification = matches!(args.mode.surface, Some(SurfaceWait::Notification));
    let named = [
        (args.mode.ms.is_some(), WaitKind::Sleep),
        (args.mode.element.is_some(), WaitKind::Element),
        (
            args.mode.window.is_some() && args.mode.event.is_none(),
            WaitKind::Window,
        ),
        (args.mode.text.is_some() && !notification, WaitKind::Text),
        (args.mode.surface.is_some(), surface_kind(args)),
        (args.mode.event.is_some(), WaitKind::Event),
    ];
    let mut chosen = named.into_iter().filter(|(present, _)| *present);
    match (chosen.next(), chosen.next()) {
        (Some((_, kind)), None) => Ok(kind),
        (None, _) => Err(missing_wait_mode()),
        (Some(_), Some(_)) => Err(crate::commands::wait_mode::ambiguous_wait_mode()),
    }
}

fn surface_kind(args: &WaitArgs) -> WaitKind {
    match args.mode.surface {
        Some(SurfaceWait::Menu | SurfaceWait::MenuClosed) => WaitKind::Menu,
        Some(SurfaceWait::Notification) => WaitKind::Notification,
        _ => WaitKind::Surface,
    }
}

/// An option that only some modes read is refused under any other mode,
/// instead of being ignored.
pub(crate) fn reject_foreign_options(args: &WaitArgs, kind: WaitKind) -> Result<(), AppError> {
    use WaitKind::{Element, Event, Menu, Notification, Surface, Text, Window};
    let scoped_to_window = &[Text, Menu, Surface, Event];
    let options = [
        OwnedOption {
            flag: "--predicate",
            present: args.predicate.predicate.is_some(),
            owners: &[Element],
        },
        OwnedOption {
            flag: "--value",
            present: args.predicate.value.is_some(),
            owners: &[Element],
        },
        OwnedOption {
            flag: "--action",
            present: args.predicate.action.is_some(),
            owners: &[Element],
        },
        OwnedOption {
            flag: "--count",
            present: args.predicate.count.is_some(),
            owners: &[Text],
        },
        OwnedOption {
            flag: "--window-id",
            present: args.mode.window_id.is_some(),
            owners: scoped_to_window,
        },
        OwnedOption {
            flag: "--app",
            present: args.app.is_some(),
            owners: &[Window, Text, Menu, Notification, Surface, Event],
        },
    ];
    for option in options {
        if option.present && !option.owners.contains(&kind) {
            return Err(foreign_option(&option, kind));
        }
    }
    Ok(())
}

fn foreign_option(option: &OwnedOption, kind: WaitKind) -> AppError {
    let owners = option
        .owners
        .iter()
        .map(|owner| owner.flag())
        .collect::<Vec<_>>()
        .join(", ");
    AppError::invalid_input_with_suggestion(
        format!(
            "{} is only valid with {owners}, not with {}",
            option.flag,
            kind.flag()
        ),
        format!("Remove {}, or pair it with {owners}.", option.flag),
    )
}

fn missing_wait_mode() -> AppError {
    AppError::invalid_input(
        "Provide a duration (ms), --menu, --menu-closed, --notification, --surface, --event, --element <ref>, --window <title>, or --text <text>",
    )
}
