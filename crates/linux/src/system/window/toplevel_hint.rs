use serde_json::{Map, Value, json};

/// One toplevel handle as the compositor described it. Only a title and an
/// app id are known; the handle carries no process id.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct ToplevelHint {
    pub(crate) title: Option<String>,
    pub(crate) app_id: Option<String>,
    pub(crate) activated: bool,
    pub(crate) activation_known: bool,
    pub(crate) closed: bool,
}

/// How far a native window can be tied to a toplevel handle. No variant is
/// authoritative: neither toplevel protocol carries a process id or any
/// credential, so a match is a hint at best. Native Wayland window control is
/// refused for that reason: no authoritative join exists between a toplevel
/// handle and an AT-SPI frame. The protocols carry no pid (P10-3), the only
/// shared key is the window title (P10-5), twin windows share title, app id and
/// pid (P10-6), and a window with no AT-SPI frame is common (P10-11).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HintMatch {
    None,
    Hint,
    Ambiguous,
}

impl HintMatch {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Hint => "hint",
            Self::Ambiguous => "ambiguous",
        }
    }

    /// The details every refused control request on a native window adds.
    pub(crate) fn refusal_details(self) -> Map<String, Value> {
        let Value::Object(details) = json!({
            "correlation": self.as_str(),
            "reason": "no_authoritative_join",
        }) else {
            return Map::new();
        };
        details
    }
}

/// Counts the handles that carry the frame's title and, when the toolkit
/// reported one, its app id. A closed handle never counts.
pub(crate) fn classify(title: &str, app_hint: Option<&str>, handles: &[ToplevelHint]) -> HintMatch {
    let matching = handles
        .iter()
        .filter(|handle| !handle.closed)
        .filter(|handle| handle.title.as_deref() == Some(title))
        .filter(|handle| app_hint.is_none_or(|hint| handle.app_id.as_deref() == Some(hint)))
        .count();
    match matching {
        0 => HintMatch::None,
        1 => HintMatch::Hint,
        _ => HintMatch::Ambiguous,
    }
}

/// Whether the compositor's own record of the activated toplevel agrees with a
/// frame that reports itself the one active window. A compositor that gives no
/// activation state cannot prove it, several activated toplevels are
/// contradictory, and a title that is blank, names no toplevel, several, or one
/// that is not activated disagrees.
pub(crate) fn activated_agrees(title: &str, handles: &[ToplevelHint]) -> bool {
    if title.trim().is_empty() {
        return false;
    }
    let mut activated = handles
        .iter()
        .filter(|handle| !handle.closed && handle.activation_known && handle.activated);
    let (Some(only), None) = (activated.next(), activated.next()) else {
        return false;
    };
    let titled = handles
        .iter()
        .filter(|handle| !handle.closed && handle.title.as_deref() == Some(title))
        .count();
    titled == 1 && only.title.as_deref() == Some(title)
}

#[cfg(test)]
#[path = "toplevel_hint_tests.rs"]
mod tests;
