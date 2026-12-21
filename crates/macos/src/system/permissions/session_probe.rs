use agent_desktop_core::{AdapterError, DeliverySemantics, ErrorCode, SessionAvailability};

const LOCKED_KEY: &str = "CGSSessionScreenIsLocked";
const ON_CONSOLE_KEY: &str = "kCGSSessionOnConsoleKey";

/// Reads the session state once. A null dictionary means the process has no
/// window-server session at all, which is what an SSH login or a launchd
/// daemon sees.
pub(crate) fn read() -> SessionAvailability {
    platform::read_flags().map_or(
        SessionAvailability::NoConsoleSession,
        |(console, locked)| classify(console, locked),
    )
}

/// A locked screen wins over a console flag, because the lock screen is what
/// makes the display and other apps unreadable. A session that is not on the
/// console is another user's session after a fast user switch.
pub(crate) fn classify(on_console: Option<bool>, locked: Option<bool>) -> SessionAvailability {
    if locked == Some(true) {
        return SessionAvailability::ScreenLocked;
    }
    if on_console == Some(false) {
        return SessionAvailability::NoConsoleSession;
    }
    SessionAvailability::Unlocked
}

pub(crate) fn unavailable_error(state: SessionAvailability) -> AdapterError {
    session_error(state, DeliverySemantics::not_delivered())
}

/// Builds the session refusal for an operation that says how far it got: only
/// a failure that never reached the application may invite a plain retry.
fn session_error(state: SessionAvailability, disposition: DeliverySemantics) -> AdapterError {
    let (message, remedy) = match state {
        SessionAvailability::NoConsoleSession => (
            "This process has no active console session, so the display and other apps cannot be observed or driven",
            "Run agent-desktop from the logged-in user's console session, not from a detached or switched-away session.",
        ),
        _ => (
            "The screen is locked, so the display and other apps cannot be observed or driven",
            "Unlock the Mac; agent-desktop cannot unlock it.",
        ),
    };
    let next_step = if disposition == DeliverySemantics::not_delivered() {
        "Then run the command again."
    } else {
        "Then read the current state with a fresh snapshot before deciding whether to repeat the command."
    };
    AdapterError::new(ErrorCode::ActionFailed, message)
        .with_details(serde_json::json!({
            "kind": state.as_str(),
            "session": state.as_str(),
        }))
        .with_disposition(disposition)
        .with_suggestion(format!("{remedy} {next_step}"))
}

/// A failure a locked or console-less session explains: the display
/// inventory is empty, or a window that is on screen exposes no accessibility
/// element. Nothing else is rewritten.
fn session_symptom(error: &AdapterError) -> bool {
    error.code == ErrorCode::AppUnresponsive
        || error
            .details
            .as_ref()
            .and_then(|details| details["kind"].as_str())
            == Some("window_without_accessibility_element")
}

/// Rewrites a failure the session state accounts for. The rewrite keeps the
/// original disposition, because naming the cause says nothing about whether
/// the operation already reached the application.
pub(crate) fn explain(
    error: AdapterError,
    read_session: impl FnOnce() -> SessionAvailability,
) -> AdapterError {
    if !session_symptom(&error) {
        return error;
    }
    match read_session() {
        SessionAvailability::Unlocked => error,
        state => {
            let detail = format!("{}: {}", error.code.as_str(), error.message);
            session_error(state, error.disposition).with_platform_detail(detail)
        }
    }
}

mod platform {
    use core_foundation::{base::TCFType, string::CFString};
    use core_foundation_sys::{
        base::{CFGetTypeID, CFRelease, CFTypeRef},
        dictionary::{CFDictionaryGetValue, CFDictionaryRef},
        number::{CFBooleanGetTypeID, CFBooleanGetValue, CFBooleanRef},
    };
    use std::ffi::c_void;

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGSessionCopyCurrentDictionary() -> CFDictionaryRef;
    }

    pub(super) fn read_flags() -> Option<(Option<bool>, Option<bool>)> {
        unsafe {
            let dictionary = CGSessionCopyCurrentDictionary();
            if dictionary.is_null() {
                return None;
            }
            let flags = (
                flag(dictionary, super::ON_CONSOLE_KEY),
                flag(dictionary, super::LOCKED_KEY),
            );
            CFRelease(dictionary.cast::<c_void>());
            Some(flags)
        }
    }

    unsafe fn flag(dictionary: CFDictionaryRef, key: &str) -> Option<bool> {
        let key = CFString::new(key);
        let value: CFTypeRef =
            unsafe { CFDictionaryGetValue(dictionary, key.as_concrete_TypeRef().cast::<c_void>()) };
        if value.is_null() || unsafe { CFGetTypeID(value) } != unsafe { CFBooleanGetTypeID() } {
            return None;
        }
        Some(unsafe { CFBooleanGetValue(value as CFBooleanRef) })
    }
}

#[cfg(test)]
#[path = "session_probe_tests.rs"]
mod tests;
