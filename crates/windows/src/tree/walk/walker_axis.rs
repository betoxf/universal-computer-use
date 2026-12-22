/// Which enumeration or post-enumeration refresh call faulted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EnumerationAxis {
    FirstChild,
    NextSibling,
    Refresh,
}

impl EnumerationAxis {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::FirstChild => "first_child",
            Self::NextSibling => "next_sibling",
            Self::Refresh => "refresh",
        }
    }
}
