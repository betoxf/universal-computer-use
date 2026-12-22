//! One cursor overlay renderer's life, from spawn to the `rendered` answer.
//!
//! `Drawn` is the only state that reports rendered. It is reached only by
//! `SpawnStarted`, `PeerVerified`, `FrameAcknowledged` in that order: the process
//! started, the endpoint belongs to it, and it acknowledged a control after it
//! committed its frame. Any other event ends in `Failed`.

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum RendererState {
    NotStarted,
    Spawned,
    PeerVerified,
    Drawn,
    Failed,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum RendererEvent {
    SpawnRefused,
    SpawnStarted,
    PeerVerified,
    PeerRejected,
    FrameAcknowledged,
    DeadlineElapsed,
}

impl RendererState {
    pub fn on(self, event: RendererEvent) -> Self {
        use RendererEvent as E;
        use RendererState as S;
        match (self, event) {
            (S::NotStarted, E::SpawnStarted) => S::Spawned,
            (S::Spawned, E::PeerVerified) => S::PeerVerified,
            (S::PeerVerified, E::FrameAcknowledged) => S::Drawn,
            (S::Drawn, _) => S::Drawn,
            _ => S::Failed,
        }
    }

    pub fn is_rendered(self) -> bool {
        self == Self::Drawn
    }
}

#[cfg(test)]
#[path = "renderer_lifecycle_tests.rs"]
mod tests;
