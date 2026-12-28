//! What a private path and a protected ACE must survive before Win32 sees
//! them: a name is resolved into the kernel's own form, and a SID is checked
//! against its declared layout before any call reads it.

use super::{ValidSid, verbatim_path, wide_null};
use crate::system::runtime::token_sid::SidBuffer;
use std::path::Path;
use windows_sys::Win32::Security::WinLocalSystemSid;

fn shown(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// The review that added this case found `.` and `..` surviving into a
/// verbatim name, where Win32 no longer resolves them: the path then named a
/// directory that does not exist instead of the one written.
#[test]
fn an_absolute_path_resolves_its_segments_and_separators_before_the_prefix() {
    for (written, kernel) in [
        (
            r"C:\Users\user\state\segment.jsonl",
            r"\\?\C:\Users\user\state\segment.jsonl",
        ),
        ("C:/Users/user/state", r"\\?\C:\Users\user\state"),
        (
            r"C:\Users\user\.\state\..\state",
            r"\\?\C:\Users\user\state",
        ),
        (
            r"\\server\share\state\segment.jsonl",
            r"\\?\UNC\server\share\state\segment.jsonl",
        ),
        ("//server/share/state", r"\\?\UNC\server\share\state"),
    ] {
        assert_eq!(
            shown(&verbatim_path(Path::new(written)).unwrap()),
            kernel,
            "{written} must name what Win32 would have named"
        );
    }
}

#[test]
fn a_verbatim_or_device_path_is_left_as_written() {
    for path in [r"\\?\C:\state\segment.jsonl", r"\\.\C:\state\segment.jsonl"] {
        assert_eq!(shown(&verbatim_path(Path::new(path)).unwrap()), path);
    }
}

#[test]
fn a_relative_path_resolves_to_an_absolute_kernel_name() {
    let resolved = verbatim_path(Path::new(".")).unwrap();

    assert!(
        resolved.is_absolute(),
        "{} is not absolute",
        resolved.display()
    );
    assert!(shown(&resolved).starts_with(r"\\?\"));
}

#[test]
fn a_path_longer_than_max_path_keeps_its_prefix() {
    let segment = "d".repeat(60);
    let long = format!(r"C:\{0}\{0}\{0}\{0}\{0}", segment);
    assert!(long.len() > 260, "the fixture must exceed MAX_PATH");

    assert_eq!(
        shown(&verbatim_path(Path::new(&long)).unwrap()),
        format!(r"\\?\{long}")
    );
}

#[test]
fn an_interior_nul_is_refused() {
    let refused = wide_null(Path::new("C:\\state\\seg\u{0}ment.jsonl")).unwrap_err();

    assert_eq!(refused.kind(), std::io::ErrorKind::InvalidData);
}

#[test]
fn a_well_known_sid_is_accepted_at_its_measured_length() {
    let bytes = system_sid_bytes();

    let sid = ValidSid::new(&bytes).unwrap();

    assert_eq!(sid.len(), bytes.len());
    assert!(!sid.as_psid().is_null());
}

#[test]
fn a_sid_that_is_not_one_complete_revision_one_sid_is_refused() {
    let bytes = system_sid_bytes();
    let mut padded = bytes.clone();
    padded.push(0);
    let mut unknown_revision = bytes.clone();
    unknown_revision[0] = 2;
    let mut too_many_sub_authorities = bytes.clone();
    too_many_sub_authorities[1] = 200;

    for candidate in [
        &bytes[..4],
        &bytes[..bytes.len() - 1],
        padded.as_slice(),
        unknown_revision.as_slice(),
        too_many_sub_authorities.as_slice(),
    ] {
        let refused = ValidSid::new(candidate).unwrap_err();
        assert_eq!(refused.kind(), std::io::ErrorKind::InvalidData);
    }
}

fn system_sid_bytes() -> Vec<u8> {
    SidBuffer::well_known(WinLocalSystemSid)
        .expect("the LocalSystem SID must be buildable")
        .as_bytes()
        .to_vec()
}
