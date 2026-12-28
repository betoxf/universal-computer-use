use super::node_attr_states::NodeAttrStates;
use agent_desktop_core::{NameEvidence, Rect};

#[derive(Debug, Clone, Default)]
pub(crate) struct NodeAttrs {
    pub(crate) role: Option<String>,
    pub(crate) subrole: Option<String>,
    pub(crate) value: Option<String>,
    pub(crate) name_evidence: NameEvidence,
    pub(crate) states: NodeAttrStates,
    pub(crate) bounds: Option<Rect>,
    pub(crate) bars: crate::tree::scroll_clip::ScrollBars,
}

impl NodeAttrs {
    pub(crate) fn has_scrollbars(&self) -> bool {
        self.bars.vertical == Some(true) || self.bars.horizontal == Some(true)
    }
}

pub(crate) fn parse_enabled(enabled: Option<String>) -> bool {
    enabled.map(|s| s == "true").unwrap_or(true)
}

pub(crate) fn parse_bool_attr(value: Option<String>) -> Option<bool> {
    value.map(|s| s == "true")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enabled_defaults_to_true_when_missing() {
        assert!(parse_enabled(None));
    }

    #[test]
    fn enabled_accepts_true_string() {
        assert!(parse_enabled(Some("true".into())));
    }

    #[test]
    fn enabled_rejects_false_string() {
        assert!(!parse_enabled(Some("false".into())));
    }

    #[test]
    fn enabled_rejects_unknown_string() {
        assert!(!parse_enabled(Some("x".into())));
    }
}
