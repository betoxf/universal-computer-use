use super::*;
use crate::system::test_support::scratch_dir::ScratchDir;

fn scratch(name: &str) -> ScratchDir {
    ScratchDir::new(&format!("ad-grant-{name}"))
}

#[test]
fn a_written_token_reads_back_from_a_private_directory() {
    let dir = scratch("roundtrip");
    write_in(&dir, "tok_A-1").expect("a write");
    assert_eq!(read_in(&dir).as_deref(), Some("tok_A-1"));
    let mode =
        std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&dir).unwrap().permissions());
    assert_eq!(mode & 0o077, 0);
    let file = std::os::unix::fs::PermissionsExt::mode(
        &std::fs::metadata(dir.join(FILE)).unwrap().permissions(),
    );
    assert_eq!(file & 0o177, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_token_outside_the_alphabet_is_neither_written_nor_read() {
    let dir = scratch("alphabet");
    assert!(write_in(&dir, "a/b").is_err());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(FILE), "a b\n").unwrap();
    assert_eq!(read_in(&dir), None);
    let _ = std::fs::remove_dir_all(&dir);
}
