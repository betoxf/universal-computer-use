//! Which file stems are this tool's own binary, for renderer spawn and peer checks.
//!
//! Release archives ship `agent-desktop`; the npm package ships
//! `agent-desktop-<os>-<arch>`. Those exact names are accepted for the asking
//! platform only.

/// The stem of the CLI as a release archive ships it.
pub const RENDERER_IMAGE_STEM: &str = "agent-desktop";

const NPM_PLATFORMS: [&str; 3] = ["darwin", "linux", "win32"];

const NPM_ARCHITECTURES: [&str; 2] = ["x64", "arm64"];

/// Whether `stem` names this tool's own binary on the npm platform `npm_os`
/// (`darwin`, `linux` or `win32`; any other value accepts only the canonical stem). The comparison is exact; a caller on a
/// case-insensitive file system folds case before asking.
pub fn is_renderer_image_stem(stem: &str, npm_os: &str) -> bool {
    if stem == RENDERER_IMAGE_STEM {
        return true;
    }
    if !NPM_PLATFORMS.contains(&npm_os) {
        return false;
    }
    stem.strip_prefix(RENDERER_IMAGE_STEM)
        .and_then(|rest| rest.strip_prefix('-'))
        .and_then(|rest| rest.strip_prefix(npm_os))
        .and_then(|rest| rest.strip_prefix('-'))
        .is_some_and(|architecture| NPM_ARCHITECTURES.contains(&architecture))
}

#[cfg(test)]
#[path = "renderer_image_tests.rs"]
mod tests;
