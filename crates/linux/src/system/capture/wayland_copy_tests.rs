//! Live tests against a headless wlroots-style compositor. They are ignored by
//! default: run them in a live session with `AGENT_DESKTOP_LIVE_MARKERS` naming the
//! marker client, which paints red, green, blue and yellow squares in the top
//! left, top right, bottom left and bottom right of its fullscreen window.
use std::io::Cursor;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use agent_desktop_core::{Deadline, ImageBuffer};
use std::path::Path;

use super::*;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const YELLOW: [u8; 3] = [255, 255, 0];
const INSET: usize = 12;

fn deadline(ms: u64) -> Deadline {
    Deadline::detached_after(ms).unwrap()
}

fn connect() -> PathBuf {
    match SessionCapabilities::current().desktop() {
        DesktopTransport::Wayland(socket) => socket.clone(),
        _ => panic!("the lab session is not a Wayland session"),
    }
}

fn swaymsg(arguments: &[&str]) {
    let status = Command::new("swaymsg")
        .args(arguments)
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "swaymsg {arguments:?}");
}

struct Markers(Child);

impl Markers {
    fn start() -> Self {
        let program = std::env::var("AGENT_DESKTOP_LIVE_MARKERS")
            .expect("AGENT_DESKTOP_LIVE_MARKERS names the marker client");
        let child = Command::new(program)
            .arg("markers")
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        Self(child)
    }
}

impl Drop for Markers {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct ExtraOutput(String);

impl ExtraOutput {
    fn create() -> Self {
        let connection = connect();
        let known = names(&Capture::open(&connection, deadline(10_000)).unwrap());
        swaymsg(&["create_output"]);
        let fresh = names(&Capture::open(&connection, deadline(10_000)).unwrap())
            .into_iter()
            .find(|name| !known.contains(name));
        Self(fresh.expect("a new output after create_output"))
    }
}

impl Drop for ExtraOutput {
    fn drop(&mut self) {
        let _ = Command::new("swaymsg")
            .args(["output", &self.0, "unplug"])
            .stdout(Stdio::null())
            .status();
    }
}

fn names(cap: &Capture) -> Vec<String> {
    cap.state
        .outputs
        .iter()
        .filter_map(|output| output.name.clone())
        .collect()
}

struct Shot {
    width: usize,
    height: usize,
    rgb: Vec<u8>,
}

impl Shot {
    fn of(image: &ImageBuffer) -> Self {
        let mut reader = png::Decoder::new(Cursor::new(&image.data))
            .read_info()
            .unwrap();
        let mut rgb = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut rgb).unwrap();
        assert_eq!((info.width, info.height), (image.width, image.height));
        Self {
            width: info.width as usize,
            height: info.height as usize,
            rgb,
        }
    }

    fn corners(&self) -> [[u8; 3]; 4] {
        let at = |x: usize, y: usize| {
            let start = (y * self.width + x) * 3;
            [self.rgb[start], self.rgb[start + 1], self.rgb[start + 2]]
        };
        let (right, bottom) = (self.width - 1 - INSET, self.height - 1 - INSET);
        [
            at(INSET, INSET),
            at(right, INSET),
            at(INSET, bottom),
            at(right, bottom),
        ]
    }

    fn has_markers(&self) -> bool {
        self.corners() == [RED, GREEN, BLUE, YELLOW]
    }
}

fn until<T>(limit: Duration, mut probe: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + limit;
    loop {
        if let Some(found) = probe() {
            return found;
        }
        assert!(
            Instant::now() < end,
            "the condition did not hold within {limit:?}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

type Route = fn(&mut Capture, usize, Deadline) -> Result<ImageBuffer, CopyFailure>;

fn ext_route(
    cap: &mut Capture,
    index: usize,
    deadline: Deadline,
) -> Result<ImageBuffer, CopyFailure> {
    let session = open_session(cap, index)?;
    run_ext(cap, &session, deadline)
}

fn shot(connection: &Path, route: Route) -> Shot {
    let mut cap = Capture::open(connection, deadline(10_000)).unwrap();
    let index = cap.pick(None).unwrap();
    Shot::of(&route(&mut cap, index, deadline(10_000)).unwrap())
}

fn scratch_listing() -> Vec<PathBuf> {
    let mut found = Vec::new();
    for root in [
        std::env::temp_dir(),
        PathBuf::from(std::env::var("XDG_RUNTIME_DIR").unwrap_or_default()),
    ] {
        if let Ok(entries) = std::fs::read_dir(root) {
            found.extend(
                entries
                    .flatten()
                    .filter(|entry| entry.path().is_file())
                    .map(|entry| entry.path()),
            );
        }
    }
    found.sort();
    found
}

#[test]
#[ignore = "needs a live headless compositor"]
fn each_route_shows_the_four_corner_markers_in_the_right_corners() {
    let _markers = Markers::start();
    let connection = connect();
    for route in [ext_route as Route, run_wlr] {
        until(Duration::from_secs(10), || {
            shot(&connection, route).has_markers().then_some(())
        });
    }
}

#[test]
#[ignore = "needs a live headless compositor"]
fn the_full_route_on_the_session_socket_returns_a_png_with_the_markers() {
    let _markers = Markers::start();
    let socket = connect();
    until(Duration::from_secs(10), || {
        let image = capture_output(&socket, None, deadline(10_000)).unwrap();
        Shot::of(&image).has_markers().then_some(())
    });
}

struct Restore(&'static str);

impl Drop for Restore {
    fn drop(&mut self) {
        let _ = Command::new("swaymsg")
            .args(["output", self.0, "transform", "normal"])
            .stdout(Stdio::null())
            .status();
    }
}

#[test]
#[ignore = "needs a live headless compositor"]
fn every_output_transform_yields_an_upright_image_swapped_only_for_quarter_turns() {
    let _markers = Markers::start();
    let _restore = Restore("HEADLESS-1");
    let connection = connect();
    let first = until(Duration::from_secs(10), || {
        let image = shot(&connection, ext_route);
        image.has_markers().then_some((image.width, image.height))
    });
    for (name, swapped) in [
        ("90", true),
        ("180", false),
        ("270", true),
        ("flipped", false),
        ("flipped-90", true),
        ("flipped-180", false),
        ("flipped-270", true),
        ("normal", false),
    ] {
        swaymsg(&["output", "HEADLESS-1", "transform", name]);
        let want = if swapped { (first.1, first.0) } else { first };
        for route in [ext_route as Route, run_wlr] {
            until(Duration::from_secs(10), || {
                let image = shot(&connection, route);
                ((image.width, image.height) == want && image.has_markers()).then_some(())
            });
        }
    }
}

#[test]
#[ignore = "needs a live headless compositor"]
fn a_mode_change_after_the_batch_costs_one_reallocation_and_the_new_size() {
    let extra = ExtraOutput::create();
    let connection = connect();
    let mut cap = Capture::open(&connection, deadline(10_000)).unwrap();
    let index = cap.pick(Some(&extra.0)).unwrap();
    let session = open_session(&cap, index).unwrap();
    assert!(cap.wait(deadline(5_000), |s| s.ext.done_count > 0).unwrap());
    swaymsg(&["output", &extra.0, "mode", "800x600"]);
    let image = run_ext(&mut cap, &session, deadline(10_000)).unwrap();
    assert_eq!((image.width, image.height), (800, 600));
    assert_eq!(cap.state.ext.begin(), 3, "one failed frame, one good frame");
}

#[test]
#[ignore = "needs a live headless compositor"]
fn a_session_stopped_before_the_frame_is_ready_fails_and_writes_no_file() {
    let extra = ExtraOutput::create();
    let connection = connect();
    let before = scratch_listing();
    let mut cap = Capture::open(&connection, deadline(10_000)).unwrap();
    let index = cap.pick(Some(&extra.0)).unwrap();
    let session = open_session(&cap, index).unwrap();
    assert!(cap.wait(deadline(5_000), |s| s.ext.done_count > 0).unwrap());
    swaymsg(&["output", &extra.0, "unplug"]);
    let outcome = run_ext(&mut cap, &session, deadline(10_000));
    assert!(
        matches!(outcome, Err(CopyFailure::Stopped(_))),
        "{:?}",
        outcome.map(|_| ())
    );
    assert_eq!(scratch_listing(), before);
}

#[test]
#[ignore = "needs a live headless compositor"]
fn a_removed_output_is_stopped_on_the_screencopy_route_too() {
    let extra = ExtraOutput::create();
    let connection = connect();
    let mut cap = Capture::open(&connection, deadline(10_000)).unwrap();
    let index = cap.pick(Some(&extra.0)).unwrap();
    swaymsg(&["output", &extra.0, "unplug"]);
    let outcome = run_wlr(&mut cap, index, deadline(10_000));
    assert!(
        matches!(outcome, Err(CopyFailure::Stopped(_))),
        "{:?}",
        outcome.map(|_| ())
    );
}

#[test]
#[ignore = "needs a live headless compositor"]
fn an_idle_second_frame_ends_at_its_deadline_and_leaves_the_connection_alive() {
    let extra = ExtraOutput::create();
    let connection = connect();
    let mut cap = Capture::open(&connection, deadline(10_000)).unwrap();
    let index = cap.pick(Some(&extra.0)).unwrap();
    let session = open_session(&cap, index).unwrap();
    run_ext(&mut cap, &session, deadline(5_000)).unwrap();
    let started = Instant::now();
    let outcome = run_ext(&mut cap, &session, deadline(1_500));
    assert!(
        matches!(outcome, Err(CopyFailure::Failed(_))),
        "{:?}",
        outcome.map(|_| ())
    );
    assert!(started.elapsed() < Duration::from_millis(2_500));
    drop(session);
    cap.settle(deadline(5_000)).unwrap();
    assert!(!cap.state.ext.stopped);
    let fresh = open_session(&cap, index).unwrap();
    run_ext(&mut cap, &fresh, deadline(5_000)).unwrap();
}
