use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum Modifier {
    #[serde(alias = "Cmd")]
    Meta,
    Ctrl,
    Alt,
    Shift,
    LeftMeta,
    RightMeta,
    LeftCtrl,
    RightCtrl,
    LeftAlt,
    RightAlt,
    LeftShift,
    RightShift,
}

const NEUTRAL_NAMES: [(&str, Modifier); 11] = [
    ("meta", Modifier::Meta),
    ("cmd", Modifier::Meta),
    ("command", Modifier::Meta),
    ("super", Modifier::Meta),
    ("win", Modifier::Meta),
    ("ctrl", Modifier::Ctrl),
    ("control", Modifier::Ctrl),
    ("alt", Modifier::Alt),
    ("option", Modifier::Alt),
    ("opt", Modifier::Alt),
    ("shift", Modifier::Shift),
];

fn neutral(name: &str, case_insensitive: bool) -> Option<Modifier> {
    NEUTRAL_NAMES
        .iter()
        .find(|(alias, _)| {
            if case_insensitive {
                alias.eq_ignore_ascii_case(name)
            } else {
                *alias == name
            }
        })
        .map(|(_, modifier)| modifier.clone())
}

fn sided(name: &str, side_left: bool, case_insensitive: bool) -> Option<Modifier> {
    let modifier = neutral(name, case_insensitive)?;
    Some(match (side_left, modifier) {
        (true, Modifier::Meta) => Modifier::LeftMeta,
        (false, Modifier::Meta) => Modifier::RightMeta,
        (true, Modifier::Ctrl) => Modifier::LeftCtrl,
        (false, Modifier::Ctrl) => Modifier::RightCtrl,
        (true, Modifier::Alt) => Modifier::LeftAlt,
        (false, Modifier::Alt) => Modifier::RightAlt,
        (true, Modifier::Shift) => Modifier::LeftShift,
        (false, Modifier::Shift) => Modifier::RightShift,
        (_, other) => other,
    })
}

impl Modifier {
    /// Parses a modifier name. The side-neutral names are `meta` (aliases
    /// `cmd`, `command`, `super`, `win`), `ctrl` (`control`), `alt` (`option`,
    /// `opt`) and `shift`; a leading `l` or `r` names one physical key, such as
    /// `lcmd`, `rwin`, `lsuper`, `lalt`, `lopt`, `lctrl` or `rshift`.
    pub fn from_name(name: &str) -> Option<Self> {
        if let Some(modifier) = neutral(name, false) {
            return Some(modifier);
        }
        let (first, rest) = name.split_at_checked(1)?;
        match first {
            "l" => sided(rest, true, false),
            "r" => sided(rest, false, false),
            _ => None,
        }
    }

    /// Parses a side-specific name, ignoring ASCII case, without allocating.
    pub fn side_from_name(name: &str) -> Option<Self> {
        match name.as_bytes().first()? {
            b'l' | b'L' => sided(name.get(1..)?, true, true),
            b'r' | b'R' => sided(name.get(1..)?, false, true),
            _ => None,
        }
    }

    /// The side-neutral modifier: `LeftMeta` and `RightMeta` become `Meta`.
    pub fn generic(&self) -> Self {
        match self {
            Self::LeftMeta | Self::RightMeta => Self::Meta,
            Self::LeftCtrl | Self::RightCtrl => Self::Ctrl,
            Self::LeftAlt | Self::RightAlt => Self::Alt,
            Self::LeftShift | Self::RightShift => Self::Shift,
            other => other.clone(),
        }
    }

    pub fn is_side_specific(&self) -> bool {
        !matches!(self, Self::Meta | Self::Ctrl | Self::Alt | Self::Shift)
    }

    /// The side-neutral name used to compare shortcuts, with `meta_name` for
    /// the platform's own name of the Meta key.
    pub fn canonical_name(&self, meta_name: &'static str) -> &'static str {
        match self.generic() {
            Self::Ctrl => "ctrl",
            Self::Alt => "alt",
            Self::Shift => "shift",
            _ => meta_name,
        }
    }
}
