/// What one complete observation showed about whether a renderer needs
/// accessibility activation.
#[derive(Clone, Copy)]
pub(crate) struct RendererEvidence {
    pub(crate) web_surface: bool,
    pub(crate) absence_proven: bool,
    pub(crate) native_content: bool,
}

const NATIVE_CONTENT_ROLES: [&str; 7] = [
    "scrollarea",
    "table",
    "outline",
    "list",
    "row",
    "cell",
    "grid",
];

pub(crate) fn is_native_content_role(role: &str) -> bool {
    NATIVE_CONTENT_ROLES.contains(&role)
}

#[cfg(test)]
#[path = "renderer_evidence_tests.rs"]
mod tests;
