use crate::{AdapterError, ErrorCode, InteractionPolicy};
use serde::{Deserialize, Serialize};

/// One notification as the operating system reports it for display.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationInfo {
    pub index: usize,
    pub app_name: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub actions: Vec<String>,
}

/// The caller's narrowing of a notification listing. Every field left empty
/// keeps the listing unfiltered along that dimension.
#[derive(Debug, Clone, Default)]
pub struct NotificationFilter {
    pub app: Option<String>,
    pub text: Option<String>,
    pub limit: Option<usize>,
}

/// The identity a caller expects a notification read at an index to still
/// carry. An empty identity accepts whatever sits at that index.
#[derive(Debug, Clone, Default)]
pub struct NotificationIdentity {
    pub expected_app: Option<String>,
    pub expected_title: Option<String>,
}

impl NotificationIdentity {
    pub fn is_empty(&self) -> bool {
        self.expected_app.as_deref().is_none_or(str::is_empty)
            && self.expected_title.as_deref().is_none_or(str::is_empty)
    }

    pub fn matches(&self, info: &NotificationInfo) -> bool {
        self.expected_app
            .as_ref()
            .is_none_or(|expected| expected == &info.app_name)
            && self
                .expected_title
                .as_ref()
                .is_none_or(|expected| expected == &info.title)
    }
}

/// Confirms the notification read at `index` is still the one the caller
/// observed. An absent or empty identity accepts any entry; otherwise the
/// expected app and title must match, and a mismatch means the list moved.
pub fn verify_notification_identity(
    index: usize,
    identity: Option<&NotificationIdentity>,
    info: &NotificationInfo,
) -> Result<(), AdapterError> {
    if identity.is_none_or(|value| value.is_empty() || value.matches(info)) {
        return Ok(());
    }
    Err(AdapterError::new(
        ErrorCode::NotificationNotFound,
        format!("Notification at index {index} no longer matches its expected identity"),
    )
    .with_suggestion("Run list-notifications again and retry with the freshly-observed index"))
}

/// A request to dismiss every notification the caller's filter leaves.
pub struct DismissAllNotificationsRequest<'a> {
    pub app_filter: Option<&'a str>,
    pub policy: InteractionPolicy,
}

/// A request to dismiss the single notification at `index`, identified by the
/// entry the caller observed there.
pub struct DismissNotificationRequest<'a> {
    pub index: usize,
    pub app_filter: Option<&'a str>,
    pub identity: &'a NotificationIdentity,
    pub policy: InteractionPolicy,
}

/// A request to press the named action of the notification at `index`.
pub struct NotificationActionRequest<'a> {
    pub index: usize,
    pub identity: &'a NotificationIdentity,
    pub action_name: &'a str,
    pub policy: InteractionPolicy,
}

#[cfg(test)]
#[path = "notifications_tests.rs"]
mod tests;
