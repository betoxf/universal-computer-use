use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::scratch_dir::ScratchDir;

const BOOT_LIMIT: Duration = Duration::from_secs(20);
const COMPOSITOR: &str = "sway";
const CONTROL: &str = "swaymsg";

/// A private headless wlroots session for tests that need real globals. It
/// listens on its own socket in its own runtime directory and dies with the
/// value.
pub(crate) struct HeadlessSession {
    child: Child,
    runtime: ScratchDir,
    socket: PathBuf,
    control: PathBuf,
}

impl HeadlessSession {
    pub(crate) fn available() -> bool {
        Command::new(COMPOSITOR)
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }

    pub(crate) fn start() -> Self {
        let runtime = ScratchDir::new("headless-session");
        let config = runtime.join("config");
        std::fs::write(&config, "").expect("an empty config");
        let child = Command::new(COMPOSITOR)
            .args(["--unsupported-gpu", "-c"])
            .arg(&config)
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DISPLAY")
            .env("XDG_RUNTIME_DIR", runtime.path())
            .env("WLR_BACKENDS", "headless")
            .env("WLR_LIBINPUT_NO_DEVICES", "1")
            .env("WLR_RENDERER", "pixman")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the compositor starts");
        let mut session = Self {
            child,
            socket: runtime.join("wayland-1"),
            control: PathBuf::new(),
            runtime,
        };
        session.control = session.wait_for_control();
        session
    }

    fn wait_for_control(&mut self) -> PathBuf {
        let started = Instant::now();
        loop {
            let found = std::fs::read_dir(self.runtime.path())
                .expect("a readable runtime directory")
                .flatten()
                .map(|entry| entry.path())
                .find(|path| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.starts_with("sway-ipc."))
                });
            if let Some(control) = found
                && self.socket.exists()
            {
                return control;
            }
            assert!(
                started.elapsed() < BOOT_LIMIT,
                "the compositor never booted"
            );
            assert!(
                self.child.try_wait().expect("a waitable child").is_none(),
                "the compositor exited early"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    pub(crate) fn socket(&self) -> &std::path::Path {
        &self.socket
    }

    pub(crate) fn command(&self, text: &str) {
        let output = Command::new(CONTROL)
            .arg("-s")
            .arg(&self.control)
            .arg("--")
            .args(text.split_whitespace())
            .output()
            .expect("the control tool runs");
        assert!(
            output.status.success(),
            "{text}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

impl Drop for HeadlessSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
