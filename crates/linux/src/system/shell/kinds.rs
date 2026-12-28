use super::container::Landmark;
use super::detect::Fact;
use super::light::Light;
use agent_desktop_core::SnapshotSurface;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ShellKind {
    Dock,
    Tray,
    MessageList,
    SystemMenu,
}

pub(crate) fn kind_of(surface: SnapshotSurface) -> Option<ShellKind> {
    match surface {
        SnapshotSurface::Taskbar => Some(ShellKind::Dock),
        SnapshotSurface::SystemTray => Some(ShellKind::Tray),
        SnapshotSurface::ActionCenter => Some(ShellKind::MessageList),
        SnapshotSurface::QuickSettings => Some(ShellKind::SystemMenu),
        _ => None,
    }
}

pub(crate) fn title_of(kind: ShellKind) -> &'static str {
    match kind {
        ShellKind::Dock => "Dock",
        ShellKind::Tray => "Top bar tray",
        ShellKind::MessageList => "Message list",
        ShellKind::SystemMenu => "System menu",
    }
}

const PRESENTED: [ShellKind; 2] = [ShellKind::Tray, ShellKind::MessageList];

/// The kinds a session can snapshot: those whose container lives in the shell
/// tree, which is the only fact they depend on.
pub(crate) fn advertised(tree: &Fact) -> Vec<SnapshotSurface> {
    match tree {
        Fact::Present => PRESENTED
            .iter()
            .map(|kind| match kind {
                ShellKind::Tray => SnapshotSurface::SystemTray,
                ShellKind::MessageList => SnapshotSurface::ActionCenter,
                ShellKind::SystemMenu => SnapshotSurface::QuickSettings,
                ShellKind::Dock => SnapshotSurface::Taskbar,
            })
            .collect(),
        Fact::Absent(_) | Fact::Unreadable(_) => Vec::new(),
    }
}

/// A requested shell container or opener, requiring structural identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Anchor {
    Landmark(Landmark),
    SystemButton,
}

/// How far a walk goes into one node it has read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reach {
    Enter,
    Leaf,
    Skip,
}

/// An anchor found in the tree and the container it stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Located {
    pub(crate) anchor: Light,
    pub(crate) container: Light,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CallFailure {
    NoService,
    Transport(String),
}

#[cfg(test)]
#[path = "kinds_tests.rs"]
mod tests;
