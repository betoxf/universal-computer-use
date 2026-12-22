use std::path::Path;

use super::*;

const HEADER: &str = "Num       RefCount Protocol Flags    Type St Inode Path\n";

fn table(rows: &[&str]) -> Vec<u8> {
    format!("{HEADER}{}", rows.join("\n")).into_bytes()
}

#[test]
fn a_socket_file_is_named_by_its_own_row() {
    let rows = table(&[
        "0000000000000000: 00000002 00000000 00010000 0001 01 4242 /run/user/1000/wayland-0",
    ]);
    let path = Path::new("/run/user/1000/wayland-0");
    assert!(is_listening(&rows, path));
    assert_eq!(
        listening_inodes(&rows, path),
        HashSet::from(["socket:[4242]".to_owned()])
    );
}

#[test]
fn a_carriage_return_is_part_of_the_name() {
    let rows = table(&["0000000000000000: 00000002 00000000 00010000 0001 01 11 /tmp/sock\r"]);
    assert!(
        !is_listening(&rows, Path::new("/tmp/sock")),
        "a record ends at \\n, so the \\r belongs to the name"
    );
    assert!(is_listening(&rows, Path::new("/tmp/sock\r")));
}

#[test]
fn an_abstract_row_never_answers_for_a_filesystem_path() {
    let rows = table(&[
        "0000000000000000: 00000002 00000000 00010000 0001 01 7 @/run/user/1000/wayland-0",
    ]);
    let path = Path::new("/run/user/1000/wayland-0");
    assert!(!is_listening(&rows, path));
    assert!(listening_inodes(&rows, path).is_empty());
}

#[test]
fn a_path_of_repeated_spaces_or_tabs_matches_byte_for_byte() {
    let rows = table(&[
        "0000000000000000: 00000002 00000000 00010000 0001 01 11 /run/user/1000/way  land-0",
        "0000000000000000: 00000002 00000000 00010000 0001 01 12 /run/user/1000/tab\there-0",
    ]);
    assert!(is_listening(&rows, Path::new("/run/user/1000/way  land-0")));
    assert!(is_listening(&rows, Path::new("/run/user/1000/tab\there-0")));
    assert!(!is_listening(&rows, Path::new("/run/user/1000/way land-0")));
    assert!(!is_listening(&rows, Path::new("/run/user/1000/tab here-0")));
}

#[test]
fn a_socket_that_is_not_listening_proves_nothing() {
    let rows =
        table(&["0000000000000000: 00000003 00000000 00000000 0001 03 9 /run/user/1000/wayland-0"]);
    let path = Path::new("/run/user/1000/wayland-0");
    assert!(!is_listening(&rows, path));
    assert!(listening_inodes(&rows, path).is_empty());
}

#[test]
fn a_row_with_no_name_is_no_endpoint() {
    let rows = table(&["0000000000000000: 00000002 00000000 00010000 0001 01 4242"]);
    assert!(!is_listening(&rows, Path::new("")));
}
