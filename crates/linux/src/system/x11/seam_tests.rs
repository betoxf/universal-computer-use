use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ClientMessageEvent, ConnectionExt, CreateWindowAux, EventMask, PropMode,
    WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as WrapperExt;

use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};

pub(crate) struct Xvfb {
    child: Child,
    pub(crate) display: String,
}

impl Xvfb {
    pub(crate) fn start() -> Self {
        let mut child = Command::new("Xvfb")
            .args([
                "-displayfd",
                "1",
                "-screen",
                "0",
                "640x480x24",
                "-ac",
                "-nolisten",
                "tcp",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("Xvfb is installed in the test image");
        let mut line = String::new();
        BufReader::new(child.stdout.take().expect("piped"))
            .read_line(&mut line)
            .expect("Xvfb reports its display number");
        let display = format!(":{}", line.trim());
        Self { child, display }
    }
}

impl Xvfb {
    /// Kills the server and starts another on the same display name: a new
    /// process behind the same socket path.
    pub(crate) fn restart(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let socket =
            crate::input::held_scope::x11_socket_path(&self.display).expect("a local display");
        let _ = std::fs::remove_file(&socket);
        self.child = Command::new("Xvfb")
            .args([
                self.display.as_str(),
                "-screen",
                "0",
                "640x480x24",
                "-ac",
                "-nolisten",
                "tcp",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("Xvfb is installed in the test image");
        let started = Instant::now();
        while std::os::unix::net::UnixStream::connect(&socket).is_err() {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "Xvfb restarted"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Xvfb {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(crate) struct Seam {
    pub(crate) server: Xvfb,
    pub(crate) connection: RustConnection,
    pub(crate) root: u32,
    manager: Option<RustConnection>,
}

impl Seam {
    pub(crate) fn start() -> Self {
        let server = Xvfb::start();
        let (connection, screen) = crate::system::x11::connect(&server.display).expect("connects");
        let root = connection.setup().roots[screen].root;
        Self {
            server,
            connection,
            root,
            manager: None,
        }
    }

    pub(crate) fn caps(&self) -> SessionCapabilities {
        SessionCapabilities::for_test(
            DesktopTransport::X11Native(self.server.display.clone()),
            None,
        )
    }

    pub(crate) fn atom(&self, name: &str) -> Atom {
        self.connection
            .intern_atom(false, name.as_bytes())
            .expect("sent")
            .reply()
            .expect("interned")
            .atom
    }

    pub(crate) fn window(&self, pid: u32) -> u32 {
        self.window_at(pid, (0, 0), 0x00_20_40_60)
    }

    pub(crate) fn window_on(&self, pid: u32, background: u32) -> u32 {
        self.window_at(pid, (0, 0), background)
    }

    /// A 200x150 window of `pid`, its client at `at` in root coordinates.
    pub(crate) fn window_at(&self, pid: u32, (x, y): (i16, i16), background: u32) -> u32 {
        let id = self.connection.generate_id().expect("id");
        self.connection
            .create_window(
                0,
                id,
                self.root,
                x,
                y,
                200,
                150,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new().background_pixel(background),
            )
            .expect("created");
        let pid_atom = self.atom("_NET_WM_PID");
        self.connection
            .change_property32(PropMode::REPLACE, id, pid_atom, AtomEnum::CARDINAL, &[pid])
            .expect("pid set");
        self.connection.map_window(id).expect("mapped");
        self.connection.flush().expect("flushed");
        id
    }

    pub(crate) fn paint_root(&self, color: u32) {
        self.connection
            .change_window_attributes(
                self.root,
                &x11rb::protocol::xproto::ChangeWindowAttributesAux::new().background_pixel(color),
            )
            .expect("sent")
            .check()
            .expect("root background set");
        self.connection
            .clear_area(false, self.root, 0, 0, 0, 0)
            .expect("sent")
            .check()
            .expect("root cleared");
    }

    /// Names a window manager through `_NET_SUPPORTING_WM_CHECK` without
    /// taking the root redirect, for a test that runs its own manager.
    pub(crate) fn declare_manager(&self) {
        let check = self.window(0);
        let atom = self.atom("_NET_SUPPORTING_WM_CHECK");
        for holder in [self.root, check] {
            self.connection
                .change_property32(PropMode::REPLACE, holder, atom, AtomEnum::WINDOW, &[check])
                .expect("check set");
        }
        self.connection
            .change_property8(
                PropMode::REPLACE,
                check,
                self.atom("_NET_WM_NAME"),
                self.atom("UTF8_STRING"),
                b"Seam WM",
            )
            .expect("name set");
        self.connection.flush().expect("flushed");
    }

    pub(crate) fn become_manager(&mut self) {
        let check = self.window(0);
        let atom = self.atom("_NET_SUPPORTING_WM_CHECK");
        for holder in [self.root, check] {
            self.connection
                .change_property32(PropMode::REPLACE, holder, atom, AtomEnum::WINDOW, &[check])
                .expect("check set");
        }
        self.connection.flush().expect("flushed");
        let (manager, _) = crate::system::x11::connect(&self.server.display).expect("connects");
        manager
            .change_window_attributes(
                self.root,
                &x11rb::protocol::xproto::ChangeWindowAttributesAux::new()
                    .event_mask(EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY),
            )
            .expect("sent")
            .check()
            .expect("the manager owns the root redirect");
        self.manager = Some(manager);
    }

    pub(crate) fn next_message(&self, wait: Duration) -> Option<ClientMessageEvent> {
        let manager = self.manager.as_ref().expect("a manager is running");
        let started = Instant::now();
        while started.elapsed() < wait {
            match manager.poll_for_event().expect("connection alive") {
                Some(Event::ClientMessage(event)) => return Some(event),
                Some(_) => {}
                None => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        None
    }
}
