//! A private session bus, a private accessibility bus and the launcher that
//! serves its address, so a test can stop the accessibility daemon under a
//! client that is already connected to it.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use zbus::Connection as AsyncConnection;
use zbus::connection::Builder;

use crate::system::bus::client_lifecycle::{BUS_PATH, BUS_SERVICE};

use super::*;

pub(super) const CHILD: &str = "AD_BUS_RECOVERY_CHILD";

pub(crate) struct Daemon(Child, String);

impl Daemon {
    pub(crate) fn start(argument: &str) -> Self {
        let mut child = Command::new("dbus-daemon")
            .args(["--nofork", "--print-address=1", argument])
            .stdout(Stdio::piped())
            .spawn()
            .expect("a private dbus-daemon starts");
        let mut address = String::new();
        BufReader::new(child.stdout.take().expect("the daemon's stdout"))
            .read_line(&mut address)
            .expect("the daemon prints its address");
        Self(child, address.trim().to_owned())
    }

    pub(crate) fn address(&self) -> &str {
        &self.1
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(crate) fn bus_config(directory: &Path) -> String {
    std::fs::create_dir_all(directory.join("services")).expect("the services directory");
    let config = directory.join("bus.conf");
    std::fs::write(&config, format!(
        "<!DOCTYPE busconfig PUBLIC \"-//freedesktop//DTD D-BUS Bus Configuration 1.0//EN\" \"http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd\"><busconfig><type>session</type><listen>unix:tmpdir={}</listen><servicedir>{}/services</servicedir><policy context=\"default\"><allow send_destination=\"*\"/><allow receive_sender=\"*\"/><allow own=\"*\"/><allow user=\"*\"/></policy></busconfig>", directory.display(), directory.display()
    )).expect("the bus configuration");
    format!("--config-file={}", config.display())
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Address(Arc<Mutex<String>>);

#[zbus::interface(name = "org.a11y.Bus")]
impl Address {
    fn get_address(&self) -> String {
        self.0.lock().expect("the address lock").clone()
    }
}

struct Registry;

#[zbus::interface(name = "org.a11y.atspi.Registry")]
impl Registry {
    fn register_event(&self, _event: &str, _properties: Vec<String>, _app: &str) {}
}

struct Empty;

#[zbus::interface(name = "org.a11y.atspi.Accessible")]
impl Empty {
    fn get_children(&self) -> Vec<(String, zbus::zvariant::OwnedObjectPath)> {
        Vec::new()
    }
}

fn registry(address: &str) -> AsyncConnection {
    zbus::block_on(async {
        Builder::address(address)
            .expect("the accessibility address parses")
            .name(REGISTRY_SERVICE)
            .expect("the registry name is valid")
            .serve_at(REGISTRY_PATH, Registry)
            .expect("the registry interface registers")
            .serve_at(REGISTRY_ROOT_PATH, Empty)
            .expect("the root interface registers")
            .build()
            .await
            .expect("the registry serves the accessibility bus")
    })
}

pub(super) fn await_file(path: &Path) {
    let until = Instant::now() + Duration::from_secs(10);
    while !path.exists() {
        assert!(Instant::now() < until, "fixture handshake: {path:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A running session bus and accessibility bus. The `org.a11y.Bus` service file
/// it installs touches `activation` and fails, so any activation of the service
/// is visible from the test process.
pub(super) struct Fixture {
    daemon_config: String,
    marker: PathBuf,
    address: Arc<Mutex<String>>,
    launcher: AsyncConnection,
    session: Daemon,
    accessibility: Daemon,
    _server: AsyncConnection,
    _replacement: Option<(Daemon, AsyncConnection)>,
    directory: Scratch,
}

impl Fixture {
    pub(super) fn start(_tag: &str) -> Self {
        let directory = Scratch(
            crate::system::test_support::scratch_dir::ScratchDir::new("ad-bus-recovery")
                .into_path(),
        );
        std::fs::create_dir_all(directory.0.join("services")).expect("the services directory");
        let marker = directory.0.join("activation");
        std::fs::write(
            directory.0.join("services/org.a11y.Bus.service"),
            format!(
                "[D-BUS Service]\nName=org.a11y.Bus\nExec=/bin/sh -c 'touch {}; exit 1'\n",
                marker.display()
            ),
        )
        .expect("the activation service file");
        let daemon_config = bus_config(&directory.0);
        let session = Daemon::start(&daemon_config);
        let accessibility = Daemon::start(&daemon_config);
        let server = registry(accessibility.address());
        let address = Arc::new(Mutex::new(accessibility.address().to_owned()));
        let launcher = zbus::block_on(async {
            Builder::address(session.address())
                .expect("the session address parses")
                .name(BUS_SERVICE)
                .expect("the launcher name is valid")
                .serve_at(BUS_PATH, Address(address.clone()))
                .expect("the launcher interface registers")
                .build()
                .await
                .expect("the launcher serves the session bus")
        });
        Self {
            directory,
            session,
            daemon_config,
            marker,
            address,
            launcher,
            accessibility,
            _server: server,
            _replacement: None,
        }
    }

    pub(super) fn path(&self, name: &str) -> PathBuf {
        self.directory.0.join(name)
    }

    pub(super) fn await_marker(&self, name: &str) {
        await_file(&self.path(name));
    }

    pub(super) fn spawn(&self, test: &str) -> Child {
        Command::new(std::env::current_exe().expect("the test binary"))
            .args(["--exact", test, "--nocapture"])
            .env(CHILD, &self.directory.0)
            .env("DBUS_SESSION_BUS_ADDRESS", self.session.address())
            .env_remove("AT_SPI_BUS_ADDRESS")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the child test starts")
    }

    pub(super) fn await_marker_or_failure(&self, mut child: Child, name: &str) -> Child {
        let until = Instant::now() + Duration::from_secs(10);
        while !self.path(name).exists() {
            if child.try_wait().expect("the child's status").is_some() {
                let output = child.wait_with_output().expect("the child's output");
                panic!("{name}: {}", String::from_utf8_lossy(&output.stderr));
            }
            assert!(Instant::now() < until, "fixture handshake: {name}");
            std::thread::sleep(Duration::from_millis(5));
        }
        child
    }

    /// Stops the accessibility daemon and takes the launcher's name away, so a
    /// caller that asks for the address without `NoAutoStart` activates the
    /// empty replacement service this fixture installed.
    pub(super) fn stop_accessibility(&mut self) {
        zbus::block_on(self.launcher.release_name(BUS_SERVICE)).expect("the launcher releases");
        self.accessibility.0.kill().expect("the daemon is killed");
        self.accessibility.0.wait().expect("the daemon is reaped");
    }

    pub(super) fn relaunch(&mut self) {
        let replacement = Daemon::start(&self.daemon_config);
        let server = registry(replacement.address());
        *self.address.lock().expect("the address lock") = replacement.address().to_owned();
        zbus::block_on(self.launcher.request_name(BUS_SERVICE))
            .expect("the launcher serves the address again");
        self._replacement = Some((replacement, server));
    }

    pub(super) fn activated_a_replacement(&self) -> bool {
        self.marker.exists()
    }

    pub(super) fn finish(self, child: Child) {
        let output = child.wait_with_output().expect("the child's output");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
