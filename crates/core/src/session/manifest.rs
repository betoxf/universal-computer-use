use serde::{Deserialize, Serialize};

use crate::CursorOverlayConfig;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionManifest {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<u64>,
    #[serde(default)]
    pub trace: SessionTraceMode,
    #[serde(default)]
    pub artifacts: ArtifactsMode,
    #[serde(default, skip_serializing_if = "CursorOverlayConfig::is_disabled")]
    pub cursor_overlay: CursorOverlayConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArtifactsMode {
    Full,
    #[default]
    Events,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionTraceMode {
    On,
    #[default]
    Off,
}

impl SessionManifest {
    pub fn trace_enabled(&self) -> bool {
        matches!(self.trace, SessionTraceMode::On) && self.ended_at.is_none()
    }

    pub fn artifacts_full(&self) -> bool {
        matches!(self.artifacts, ArtifactsMode::Full) && self.ended_at.is_none()
    }
}

/// The identity of a session's manifest file on disk.
///
/// A caller stamps the file before it parses the manifest and compares a fresh
/// stamp before reusing that parse: `session end` replaces the manifest through
/// an atomic rename, so the length and modification time a stamp records both
/// move, including when another process ends the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionManifestStamp {
    len: u64,
    modified: std::time::SystemTime,
}

impl SessionManifestStamp {
    /// Stamps the session's manifest file, or returns `None` when its identity
    /// cannot be read, including when the session has no manifest, so a caller
    /// keeps no answer built on a file it could not identify.
    pub fn read(session_id: &str) -> Option<Self> {
        let path = super::manifest_path(session_id).ok()?;
        let metadata = std::fs::metadata(path).ok()?;
        if !metadata.is_file() {
            return None;
        }
        Some(Self {
            len: metadata.len(),
            modified: metadata.modified().ok()?,
        })
    }
}
