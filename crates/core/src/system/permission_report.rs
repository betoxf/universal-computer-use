use crate::system::permission_state::PermissionState;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct PermissionReport {
    pub accessibility: PermissionState,
    pub screen_recording: PermissionState,
    pub automation: PermissionState,
}

impl PermissionReport {
    pub fn accessibility_granted(&self) -> bool {
        matches!(self.accessibility, PermissionState::Granted)
    }

    pub fn screen_recording_granted(&self) -> bool {
        matches!(self.screen_recording, PermissionState::Granted)
    }

    pub fn accessibility_denied(&self) -> bool {
        matches!(self.accessibility, PermissionState::Denied { .. })
    }

    pub fn screen_recording_denied(&self) -> bool {
        matches!(self.screen_recording, PermissionState::Denied { .. })
    }

    pub fn accessibility_suggestion(&self) -> Option<&str> {
        match &self.accessibility {
            PermissionState::Denied { suggestion } => Some(suggestion.as_str()),
            PermissionState::Granted | PermissionState::NotRequired | PermissionState::Unknown => {
                None
            }
        }
    }

    pub fn screen_recording_suggestion(&self) -> Option<&str> {
        match &self.screen_recording {
            PermissionState::Denied { suggestion } => Some(suggestion.as_str()),
            PermissionState::Granted | PermissionState::NotRequired | PermissionState::Unknown => {
                None
            }
        }
    }
}

impl Default for PermissionReport {
    fn default() -> Self {
        Self {
            accessibility: PermissionState::Unknown,
            screen_recording: PermissionState::Unknown,
            automation: PermissionState::NotRequired,
        }
    }
}

/// The permissions one command can consume. Naming what to probe keeps a
/// command that never captures the screen or drives another app off those
/// probes, so it never pays their platform cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PermissionScope {
    pub accessibility: bool,
    pub screen_recording: bool,
    pub automation: bool,
}

impl PermissionScope {
    pub const NONE: Self = Self::new(false, false, false);
    pub const ACCESSIBILITY: Self = Self::new(true, false, false);
    pub const SCREEN_RECORDING: Self = Self::new(false, true, false);
    pub const ACCESSIBILITY_AND_SCREEN_RECORDING: Self = Self::new(true, true, false);
    pub const ALL: Self = Self::new(true, true, true);

    const fn new(accessibility: bool, screen_recording: bool, automation: bool) -> Self {
        Self {
            accessibility,
            screen_recording,
            automation,
        }
    }

    pub fn is_empty(self) -> bool {
        self == Self::NONE
    }

    pub fn union(self, other: Self) -> Self {
        Self {
            accessibility: self.accessibility || other.accessibility,
            screen_recording: self.screen_recording || other.screen_recording,
            automation: self.automation || other.automation,
        }
    }

    pub fn with_screen_recording(self) -> Self {
        self.union(Self::SCREEN_RECORDING)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_scope_names_exactly_the_permissions_it_asks_for() {
        assert!(PermissionScope::NONE.is_empty());
        assert!(PermissionScope::default().is_empty());
        assert!(!PermissionScope::ACCESSIBILITY.is_empty());
        assert_eq!(
            PermissionScope::SCREEN_RECORDING.union(PermissionScope::ACCESSIBILITY),
            PermissionScope::ACCESSIBILITY_AND_SCREEN_RECORDING
        );
        assert_eq!(
            PermissionScope::ACCESSIBILITY.with_screen_recording(),
            PermissionScope::ACCESSIBILITY_AND_SCREEN_RECORDING
        );
        assert_eq!(
            PermissionScope::ALL,
            PermissionScope::ACCESSIBILITY_AND_SCREEN_RECORDING.union(PermissionScope::ALL)
        );
    }

    #[test]
    fn permission_state_serializes_with_stable_state_field() {
        let report = PermissionReport {
            accessibility: PermissionState::Granted,
            screen_recording: PermissionState::Denied {
                suggestion: "grant screen recording".into(),
            },
            automation: PermissionState::NotRequired,
        };

        let value = serde_json::to_value(report).unwrap();

        assert_eq!(value["accessibility"], json!({"state": "granted"}));
        assert_eq!(
            value["screen_recording"],
            json!({"state": "denied", "suggestion": "grant screen recording"})
        );
        assert_eq!(value["automation"], json!({"state": "not_required"}));
    }
}

/// Whether the interactive session lets an agent see and drive the desktop.
/// A locked screen or a missing console session makes the display and the
/// accessibility tree of other apps unreadable, so a failure under either
/// state is explained by the session, not by the app being targeted.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionAvailability {
    Unlocked,
    ScreenLocked,
    NoConsoleSession,
}

impl SessionAvailability {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unlocked => "unlocked",
            Self::ScreenLocked => "screen_locked",
            Self::NoConsoleSession => "no_console_session",
        }
    }

    pub fn is_available(self) -> bool {
        self == Self::Unlocked
    }
}
