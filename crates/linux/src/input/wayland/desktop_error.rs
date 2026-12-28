use agent_desktop_core::{AdapterError, DeliverySemantics, ErrorCode};
use serde_json::json;

use crate::system::{NAME_HAS_NO_OWNER, SERVICE_UNKNOWN};

const ACCESS_DENIED: &str = "org.freedesktop.DBus.Error.AccessDenied";

pub(crate) fn unsupported_backend(error: impl std::fmt::Display) -> AdapterError {
    AdapterError::new(
        ErrorCode::PlatformNotSupported,
        "The Mutter RemoteDesktop input capability could not be verified in this Wayland session",
    )
    .with_platform_detail(error.to_string())
    .with_suggestion(
        "Use semantic AT-SPI actions, or a session exposing org.gnome.Mutter.RemoteDesktop",
    )
}

pub(crate) fn semantic_action_refusal(message: impl Into<String>) -> AdapterError {
    AdapterError::new(ErrorCode::ActionNotSupported, message)
        .with_suggestion("Use the semantic action on the element instead of physical input")
        .with_details(json!({ "physical_delivery_started": false }))
        .with_disposition(DeliverySemantics::not_delivered())
}

pub(crate) fn creation_failure(error: AdapterError) -> AdapterError {
    match error.code {
        ErrorCode::Timeout => AdapterError::timeout(
            "The compositor input service did not answer session creation in time",
        )
        .with_suggestion(
            "The desktop session is busy or its input service is unreachable; retry, or use the semantic action",
        )
        .with_details(json!({ "physical_delivery_started": false }))
        .with_disposition(DeliverySemantics::not_delivered()),
        _ => error,
    }
}

pub(crate) fn classify_call(error: &zbus::Error) -> AdapterError {
    match error {
        _ if crate::system::is_timed_out(error) => {
            AdapterError::timeout("The compositor did not answer the keyboard request in time")
                .with_platform_detail(error.to_string())
        }
        zbus::Error::MethodError(name, _, _)
            if matches!(
                name.as_str(),
                SERVICE_UNKNOWN | NAME_HAS_NO_OWNER | ACCESS_DENIED
            ) =>
        {
            semantic_action_refusal(
                "Keyboard input through the compositor is not available in this session",
            )
            .with_platform_detail(error.to_string())
        }
        _ => AdapterError::new(
            ErrorCode::ActionFailed,
            "The compositor rejected the keyboard request",
        )
        .with_suggestion("Retry the command; report the platform detail if it persists")
        .with_platform_detail(error.to_string()),
    }
}

#[cfg(test)]
#[path = "desktop_error_tests.rs"]
mod tests;
