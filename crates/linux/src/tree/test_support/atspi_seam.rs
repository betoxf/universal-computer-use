//! A scripted accessibility tree on a private session bus and a private
//! accessibility bus. The process that owns the scripted applications serves
//! them; the checks run in a child copy of the test binary whose environment
//! names the private buses, so production readers resolve the accessibility
//! address the way a session does and no test changes its own environment.

use std::path::PathBuf;
use std::process::{Command, Stdio};

use agent_desktop_core::Deadline;
use zbus::Connection;
use zbus::connection::Builder;

use super::scripted_tree::{Launcher, ScriptedApp, serve_app, serve_registry};
use crate::system::bus::recovery_fixture::{Daemon, bus_config};
use crate::system::{REGISTRY_ROOT_PATH, SharedBus};
use crate::tree::AtspiElement;

const LAUNCHER_SERVICE: &str = "org.a11y.Bus";
const LAUNCHER_PATH: &str = "/org/a11y/bus";
const CHILD: &str = "AD_SEAM_CHILD";
const MARKER: &str = "AD_SEAM_MARKER";
const PID: &str = "AD_SEAM_PID";
const FRAMES: &str = "AD_SEAM_FRAMES";

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Served {
    _launcher: Connection,
    _registry: Connection,
    _apps: Vec<Connection>,
}

pub(crate) struct AtspiSeam {
    _served: Served,
    session: Daemon,
    _accessibility: Daemon,
    directory: Scratch,
    frames: Vec<Vec<(String, String)>>,
}

impl AtspiSeam {
    pub(crate) fn start(apps: &[ScriptedApp]) -> Self {
        let directory =
            Scratch(crate::system::test_support::scratch_dir::ScratchDir::new("ad-as").into_path());
        let config = bus_config(&directory.0);
        let runtime = directory.0.join("run");
        std::fs::create_dir_all(&runtime).expect("the runtime directory");
        std::fs::set_permissions(
            &runtime,
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .expect("the runtime directory is private");
        let session = Daemon::start(&config);
        let accessibility = Daemon::start(&config);
        let launcher = zbus::block_on(
            Builder::address(session.address())
                .expect("the session address parses")
                .name(LAUNCHER_SERVICE)
                .expect("the launcher name is valid")
                .serve_at(LAUNCHER_PATH, Launcher(accessibility.address().to_owned()))
                .expect("the launcher interface registers")
                .build(),
        )
        .expect("the launcher serves the session bus");
        let served: Vec<(Connection, Vec<(String, String)>)> = apps
            .iter()
            .map(|app| serve_app(accessibility.address(), app))
            .collect();
        let roots: Vec<(String, String)> = served
            .iter()
            .map(|(connection, _)| {
                let name = connection.unique_name().expect("a unique name");
                (name.as_str().to_owned(), REGISTRY_ROOT_PATH.to_owned())
            })
            .collect();
        let registry = serve_registry(accessibility.address(), &roots);
        let (connections, frames) = served.into_iter().unzip();
        Self {
            _served: Served {
                _launcher: launcher,
                _registry: registry,
                _apps: connections,
            },
            session,
            _accessibility: accessibility,
            directory,
            frames,
        }
    }

    pub(crate) fn session_address(&self) -> &str {
        self.session.address()
    }

    pub(crate) fn runtime_dir(&self) -> PathBuf {
        self.directory.0.join("run")
    }

    /// Serves a display socket in this process and names it for the child, so
    /// the child's session proves this process as the owner of its display.
    /// The caller keeps the listener alive for as long as the child runs.
    pub(crate) fn serve_display(&self) -> (std::os::unix::net::UnixListener, (String, String)) {
        let socket = self.runtime_dir().join("wayland-0");
        let listener =
            std::os::unix::net::UnixListener::bind(&socket).expect("the display socket binds");
        let variable = ("WAYLAND_DISPLAY".to_owned(), socket.display().to_string());
        (listener, variable)
    }

    fn frame_lines(&self) -> String {
        let mut lines = String::new();
        for (app, frames) in self.frames.iter().enumerate() {
            for (index, (bus, path)) in frames.iter().enumerate() {
                lines.push_str(&format!("{app} {index} {bus} {path}\n"));
            }
        }
        lines
    }

    pub(crate) fn run_child(&self, test: &str, extra: &[(String, String)]) {
        let marker = self.directory.0.join("checked");
        let output = Command::new(std::env::current_exe().expect("the test binary"))
            .args(["--exact", test, "--nocapture", "--test-threads=1"])
            .env(CHILD, "1")
            .env(MARKER, &marker)
            .env(PID, std::process::id().to_string())
            .env(FRAMES, self.frame_lines())
            .env("DBUS_SESSION_BUS_ADDRESS", self.session.address())
            .env("XDG_RUNTIME_DIR", self.directory.0.join("run"))
            .env_remove("AT_SPI_BUS_ADDRESS")
            .envs(extra.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::null())
            .output()
            .expect("the child test starts");
        assert!(
            output.status.success() && marker.exists(),
            "the child check did not complete ({test}):\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

pub(crate) struct Scene {
    pub(crate) bus: SharedBus,
    pub(crate) pid: u32,
    frames: Vec<Vec<AtspiElement>>,
}

impl Scene {
    fn from_environment() -> Option<Self> {
        std::env::var_os(CHILD)?;
        let pid: u32 = std::env::var(PID).ok()?.parse().ok()?;
        let mut frames: Vec<Vec<AtspiElement>> = Vec::new();
        for line in std::env::var(FRAMES).ok()?.lines() {
            let mut fields = line.split(' ');
            let app: usize = fields.next()?.parse().ok()?;
            let (bus, path) = (fields.nth(1)?, fields.next()?);
            if frames.len() <= app {
                frames.resize_with(app + 1, Vec::new);
            }
            frames[app].push(AtspiElement::new(bus, path, pid));
        }
        Some(Self {
            bus: SharedBus::default(),
            pid,
            frames,
        })
    }

    pub(crate) fn frame(&self, app: usize, index: usize) -> AtspiElement {
        self.frames[app][index].clone()
    }

    pub(crate) fn variable(&self, name: &str) -> String {
        std::env::var(name).expect("the parent passed the variable")
    }

    pub(crate) fn deadline(&self) -> Deadline {
        Deadline::after(10_000).expect("a deadline")
    }
}

/// Whether this process is the child that runs the checks, not the parent that
/// serves the fixtures and reads what they saw.
pub(crate) fn in_child() -> bool {
    std::env::var_os(CHILD).is_some()
}

/// Runs `check` against production readers on the scripted tree. The parent
/// serves the tree, runs `setup` for any other fixture and its environment,
/// and starts this test again as the child that runs `check`; `test` is the
/// full name of the calling test. A child that never reaches its check fails.
pub(crate) fn drive<S>(
    test: &str,
    apps: &[ScriptedApp],
    setup: impl FnOnce(&AtspiSeam) -> (S, Vec<(String, String)>),
    check: impl FnOnce(&Scene),
) {
    if let Some(scene) = Scene::from_environment() {
        check(&scene);
        std::fs::write(
            std::env::var_os(MARKER).expect("the parent names the marker"),
            "",
        )
        .expect("the marker is written");
        return;
    }
    let seam = AtspiSeam::start(apps);
    let (_held, extra) = setup(&seam);
    seam.run_child(test, &extra);
}
