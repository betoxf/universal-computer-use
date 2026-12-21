//! Installs this platform's private-file operations inside the test process.
//!
//! The binary installs them in `run`, which the test harness never executes.
//! A unit test that points `AGENT_DESKTOP_HOME` at its own directory needs
//! them first: without an installed implementation, core has no owner check to
//! consult and refuses the root instead of assuming it is owned.

/// Installs the platform's private-file operations. The first call in a
/// process wins, so every test may call it.
pub(crate) fn install() {
    #[cfg(target_os = "windows")]
    let _ = agent_desktop_core::install_private_file_ops(Box::new(
        agent_desktop_windows::WindowsPrivateFile,
    ));
}

/// Creates a private scratch directory matching the host's private-root rules
/// (`0o700` on Unix, protected private DACL on Windows).
pub(crate) fn create_private_dir(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(path).expect("create private scratch dir");
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .expect("chmod private scratch dir");
    }
    #[cfg(target_os = "windows")]
    {
        use agent_desktop_core::PrivateFileOps;
        agent_desktop_windows::WindowsPrivateFile::new()
            .ensure_private(path)
            .expect("create private scratch dir");
    }
}
