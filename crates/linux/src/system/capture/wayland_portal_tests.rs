use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};

use agent_desktop_core::{DisplayInfo, Rect};

use super::*;
use crate::system::capture::wayland_portal_call::script::{Script, ScriptedPortal};
use crate::tree::test_support::atspi_seam::drive;
use crate::tree::test_support::helpers::deadline;

const PREFIX: &str = "system::capture::wayland_portal::tests::";
const DIR: &str = "AD_PORTAL_DIR";
const FILE: &str = "Screenshot.png";

type Capture<'a> =
    &'a dyn Fn(&ScreenshotTarget, Vec<DisplayInfo>) -> Result<ImageBuffer, AdapterError>;

fn scratch(name: &str) -> PathBuf {
    use std::os::unix::fs::DirBuilderExt;

    let name = agent_desktop_core::temporary_file_name(std::ffi::OsStr::new(name));
    let dir = std::env::temp_dir().join(name);
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .expect("exclusive private temporary directory");
    dir
}

fn tiny_png(width: u32, height: u32) -> Vec<u8> {
    let mut data = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13];
    data.extend_from_slice(b"IHDR");
    data.extend_from_slice(&width.to_be_bytes());
    data.extend_from_slice(&height.to_be_bytes());
    data.extend_from_slice(&[8, 2, 0, 0, 0]);
    data.extend_from_slice(&[0; 4]);
    data
}

fn display(id: &str, x: f64, width: f64, height: f64) -> DisplayInfo {
    DisplayInfo {
        id: id.into(),
        bounds: Rect {
            x,
            y: 0.0,
            width,
            height,
        },
        scale: 1.0,
        is_primary: x == 0.0,
    }
}

fn two_displays() -> Vec<DisplayInfo> {
    vec![
        display("a", 0.0, 40.0, 30.0),
        display("b", 40.0, 20.0, 20.0),
    ]
}

fn gradient_png(width: u32, height: u32) -> Vec<u8> {
    let mut data = Vec::new();
    for y in 0..height {
        for x in 0..width {
            data.extend_from_slice(&[x as u8, y as u8, 7]);
        }
    }
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("a header");
    writer.write_image_data(&data).expect("pixels");
    writer.finish().expect("done");
    out
}

fn through_portal(
    test: &str,
    script: Script,
    bytes: Vec<u8>,
    check: impl FnOnce(Capture<'_>, &Path),
) {
    drive(
        &format!("{PREFIX}{test}"),
        &[],
        |seam| {
            let dir = scratch(test);
            let path = dir.join(FILE);
            fs::write(&path, &bytes).expect("a portal file");
            let script = Script {
                answer: match script.answer {
                    crate::system::capture::wayland_portal_call::script::Answer::Respond {
                        code,
                        ..
                    } => crate::system::capture::wayland_portal_call::script::Answer::Respond {
                        code,
                        uri: Some(format!("file://{}", path.display())),
                    },
                    other => other,
                },
                ..script
            };
            (
                ScriptedPortal::serve(seam.session_address(), script),
                vec![(DIR.to_owned(), dir.to_string_lossy().into_owned())],
            )
        },
        |scene| {
            let dir = PathBuf::from(scene.variable(DIR));
            let capture = |target: &ScreenshotTarget, shown: Vec<DisplayInfo>| {
                let listing = move |_deadline: Deadline| Ok(shown.clone());
                capture_with(
                    target,
                    deadline(5_000),
                    std::slice::from_ref(&dir),
                    &listing,
                )
            };
            check(&capture, &dir.join(FILE));
        },
    );
}

fn granted(bytes: Vec<u8>, test: &str, check: impl FnOnce(Capture<'_>, &Path)) {
    through_portal(test, Script::answering(0, None), bytes, check);
}

#[test]
fn the_whole_screen_is_the_portals_png_and_its_file_is_removed() {
    granted(
        tiny_png(1280, 800),
        "the_whole_screen_is_the_portals_png_and_its_file_is_removed",
        |capture, path| {
            let image = capture(
                &ScreenshotTarget::FullScreen,
                vec![display("a", 0.0, 1280.0, 800.0)],
            )
            .expect("an image");
            assert_eq!((image.width, image.height), (1280, 800));
            assert!(!path.exists());
        },
    );
}

#[test]
fn the_whole_screen_of_two_monitors_is_the_primary_display_only() {
    granted(
        gradient_png(60, 30),
        "the_whole_screen_of_two_monitors_is_the_primary_display_only",
        |capture, path| {
            let image = capture(&ScreenshotTarget::FullScreen, two_displays()).expect("a crop");
            assert_eq!((image.width, image.height), (40, 30));
            assert!(!path.exists());
        },
    );
}

#[test]
fn a_file_that_is_not_a_png_is_an_action_failure_and_is_still_removed() {
    granted(
        b"not a png at all, only text".to_vec(),
        "a_file_that_is_not_a_png_is_an_action_failure_and_is_still_removed",
        |capture, path| {
            let error = capture(&ScreenshotTarget::FullScreen, two_displays()).expect_err("junk");
            assert_eq!(error.code, ErrorCode::ActionFailed);
            assert!(!path.exists());
        },
    );
}

#[test]
fn a_screen_target_is_the_displays_rectangle_of_the_portals_image() {
    granted(
        gradient_png(60, 30),
        "a_screen_target_is_the_displays_rectangle_of_the_portals_image",
        |capture, path| {
            let image = capture(&ScreenshotTarget::Screen(1), two_displays()).expect("a crop");
            assert_eq!((image.width, image.height), (20, 20));
            assert!(!path.exists());
        },
    );
}

#[test]
fn a_screen_of_a_mixed_scale_layout_is_cut_at_the_largest_scale() {
    granted(
        gradient_png(60, 30),
        "a_screen_of_a_mixed_scale_layout_is_cut_at_the_largest_scale",
        |capture, path| {
            let mut high = display("a", 0.0, 20.0, 15.0);
            high.scale = 2.0;
            let shown = vec![high, display("b", 20.0, 10.0, 10.0)];
            let image = capture(&ScreenshotTarget::Screen(1), shown).expect("a crop");
            assert_eq!(
                (image.width, image.height, image.scale_factor),
                (20, 20, 2.0)
            );
            assert!(!path.exists());
        },
    );
}

#[test]
fn a_display_target_that_changed_makes_no_portal_call() {
    granted(
        gradient_png(60, 30),
        "a_display_target_that_changed_makes_no_portal_call",
        |capture, path| {
            let stale = display("b", 40.0, 25.0, 20.0);
            let error = capture(
                &ScreenshotTarget::Display {
                    index: 1,
                    expected: stale,
                },
                two_displays(),
            )
            .expect_err("changed");
            assert_eq!(error.code, ErrorCode::InvalidArgs);
            assert!(path.exists());
        },
    );
}

#[test]
fn an_unknown_screen_index_makes_no_portal_call() {
    granted(
        gradient_png(60, 30),
        "an_unknown_screen_index_makes_no_portal_call",
        |capture, path| {
            let error = capture(&ScreenshotTarget::Screen(7), two_displays()).expect_err("range");
            assert_eq!(error.code, ErrorCode::InvalidArgs);
            assert!(path.exists());
        },
    );
}

#[test]
fn an_image_that_does_not_confirm_the_layout_is_unsupported_and_still_removed() {
    granted(
        gradient_png(50, 30),
        "an_image_that_does_not_confirm_the_layout_is_unsupported_and_still_removed",
        |capture, path| {
            let error =
                capture(&ScreenshotTarget::Screen(1), two_displays()).expect_err("unproven");
            assert_eq!(error.code, ErrorCode::PlatformNotSupported);
            assert!(!path.exists());
        },
    );
}

#[test]
fn a_single_monitor_fullscreen_rechecks_the_layout_after_consent() {
    granted(
        gradient_png(60, 30),
        "a_single_monitor_fullscreen_rechecks_the_layout_after_consent",
        |_, path| {
            let first = vec![display("a", 0.0, 40.0, 30.0)];
            let swapped = two_displays();
            let reads = Cell::new(0);
            let listing = |_deadline: Deadline| {
                reads.set(reads.get() + 1);
                Ok(if reads.get() == 1 {
                    first.clone()
                } else {
                    swapped.clone()
                })
            };
            let roots = [path.parent().expect("a directory").to_path_buf()];
            let error = capture_with(
                &ScreenshotTarget::FullScreen,
                deadline(5_000),
                &roots,
                &listing,
            )
            .expect_err("rearranged");
            assert_eq!(error.code, ErrorCode::ActionFailed);
            assert!(error.message.contains("layout changed"));
            assert!(!path.exists());
        },
    );
}

#[test]
fn a_png_over_the_pixel_cap_is_refused_by_the_header_check_and_still_removed() {
    granted(
        tiny_png(100_000, 100_000),
        "a_png_over_the_pixel_cap_is_refused_by_the_header_check_and_still_removed",
        |capture, path| {
            let error = capture(&ScreenshotTarget::FullScreen, two_displays()).expect_err("huge");
            assert_eq!(error.code, ErrorCode::ActionFailed);
            assert!(!path.exists());
        },
    );
}

#[test]
fn a_window_target_is_unsupported_and_makes_no_portal_call() {
    granted(
        gradient_png(60, 30),
        "a_window_target_is_unsupported_and_makes_no_portal_call",
        |capture, path| {
            let window = agent_desktop_core::WindowInfo {
                id: "w1".to_owned(),
                title: "Editor".to_owned(),
                app: "editor".to_owned(),
                pid: agent_desktop_core::ProcessId::new(4),
                process_instance: Some("instance".to_owned()),
                bounds: None,
                state: agent_desktop_core::WindowState::default(),
            };
            let error = capture(&ScreenshotTarget::ExactWindow(window), two_displays())
                .expect_err("unsupported");
            assert_eq!(error.code, ErrorCode::PlatformNotSupported);
            assert!(path.exists());
        },
    );
}

#[test]
fn repeated_fixture_names_keep_existing_contents_and_create_private_directories() {
    use std::os::unix::fs::PermissionsExt;

    let first = scratch("exclusive");
    std::fs::create_dir_all(&first).expect("first directory");
    let sentinel = first.join("sentinel");
    std::fs::write(&sentinel, b"unchanged").expect("sentinel");
    let second = scratch("exclusive");
    assert_ne!(first, second);
    assert_eq!(
        std::fs::read(sentinel).expect("preserved sentinel"),
        b"unchanged"
    );
    assert_eq!(
        std::fs::metadata(second)
            .expect("directory")
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
}
