use serde::Serialize;

macro_rules! error_codes {
    ($($variant:ident => $code:literal),+ $(,)?) => {
        #[derive(Debug, Clone, Serialize, PartialEq, Eq)]
        pub enum ErrorCode {
            $(
                #[serde(rename = $code)]
                $variant
            ),+
        }

        impl ErrorCode {
            /// Every code the envelope can carry, in declaration order.
            pub const ALL: &'static [ErrorCode] = &[$(ErrorCode::$variant),+];

            pub fn as_str(&self) -> &'static str {
                match self {
                    $(Self::$variant => $code),+
                }
            }
        }
    };
}

error_codes! {
    PermDenied => "PERM_DENIED",
    ElementNotFound => "ELEMENT_NOT_FOUND",
    AppNotFound => "APP_NOT_FOUND",
    ActionFailed => "ACTION_FAILED",
    ActionNotSupported => "ACTION_NOT_SUPPORTED",
    StaleRef => "STALE_REF",
    AmbiguousTarget => "AMBIGUOUS_TARGET",
    WindowNotFound => "WINDOW_NOT_FOUND",
    PlatformNotSupported => "PLATFORM_NOT_SUPPORTED",
    Timeout => "TIMEOUT",
    InvalidArgs => "INVALID_ARGS",
    NotificationNotFound => "NOTIFICATION_NOT_FOUND",
    SnapshotNotFound => "SNAPSHOT_NOT_FOUND",
    SandboxNotFound => "SANDBOX_NOT_FOUND",
    PolicyDenied => "POLICY_DENIED",
    AppUnresponsive => "APP_UNRESPONSIVE",
    TreeTooLarge => "TREE_TOO_LARGE",
    Internal => "INTERNAL",
    TextDropped => "TEXT_DROPPED",
}
