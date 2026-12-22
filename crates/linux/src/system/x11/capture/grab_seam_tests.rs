use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use agent_desktop_core::Deadline;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ConnectionExt, CreateGCAux, Rectangle};

use super::composite::grab_redirected;
use super::grab::{GrabError, GrabRect};
use crate::system::x11::seam::Seam;

const RECT: GrabRect = GrabRect {
    x: 0,
    y: 0,
    width: 200,
    height: 150,
};

fn deadline() -> Deadline {
    Deadline::after(5_000).expect("a deadline builds")
}

fn cover(seam: &Seam) -> u32 {
    seam.window_on(std::process::id(), 0x00_ff_ff_ff)
}

struct Painter {
    stop: Arc<AtomicBool>,
}

impl Drop for Painter {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn painter(seam: &Seam, window: u32, color: u32) -> Painter {
    let (connection, _) = crate::system::x11::connect(&seam.server.display).expect("connects");
    let stop = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stop);
    std::thread::spawn(move || {
        let gc = connection.generate_id().expect("id");
        connection
            .create_gc(gc, window, &CreateGCAux::new().foreground(color))
            .expect("gc");
        std::thread::sleep(Duration::from_millis(150));
        while !flag.load(Ordering::SeqCst) {
            let _ = connection.poly_fill_rectangle(
                window,
                gc,
                &[Rectangle {
                    x: 0,
                    y: 0,
                    width: 200,
                    height: 150,
                }],
            );
            let _ = connection.flush();
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    Painter { stop }
}

#[test]
fn a_covered_window_is_read_only_after_its_repaint_is_seen() {
    let seam = Seam::start();
    seam.paint_root(0x00_c0_80_40);
    let window = seam.window_on(std::process::id(), 0x00_c0_80_40);
    let _covering = cover(&seam);
    let _painter = painter(&seam, window, 0x00_ff_00_00);
    let raw =
        grab_redirected(&seam.connection, window, RECT, deadline()).expect("repainted pixels");
    assert_eq!(
        &raw.data[..3],
        &[0x00, 0x00, 0xff],
        "the window's own paint, not the cover"
    );
}

#[test]
fn a_redirected_read_equal_to_the_screen_beneath_is_refused() {
    let seam = Seam::start();
    seam.paint_root(0x00_c0_80_40);
    let window = seam.window_on(std::process::id(), 0x00_c0_80_40);
    let outcome = grab_redirected(&seam.connection, window, RECT, deadline());
    assert_eq!(outcome.err(), Some(GrabError::UnprovenPaint));
}
