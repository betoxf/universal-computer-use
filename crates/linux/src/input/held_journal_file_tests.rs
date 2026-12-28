use super::HeldJournal;
use super::tests::{dead, held, scratch, unit_scope};

#[test]
fn a_failed_rewrite_keeps_the_previous_record_and_reports_the_error() {
    let dir = scratch("atomic");
    let journal = HeldJournal::at(dir.clone(), unit_scope(), 111);
    journal
        .record(&held(&[37], &[]), &[])
        .expect("first record");
    std::fs::create_dir(dir.join("111.json.tmp")).expect("block the temporary file");

    journal
        .record(&held(&[37, 38], &[]), &[])
        .expect_err("the rewrite cannot complete");

    let kept = HeldJournal::at(dir, unit_scope(), 222).stale_entries(&dead);
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].keys, [37]);
}

#[test]
fn a_record_that_cannot_be_written_is_an_error() {
    let dir = scratch("blocked");
    std::fs::write(&dir, "a file where the directory belongs").expect("file");

    HeldJournal::at(dir, unit_scope(), 111)
        .record(&held(&[38], &[]), &[])
        .expect_err("no directory");
}

#[test]
fn the_journal_file_is_private_to_its_owner() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("mode");
    HeldJournal::at(dir.clone(), unit_scope(), 111)
        .record(&held(&[38], &[]), &[])
        .expect("record");

    let mode = std::fs::metadata(dir.join("111.json"))
        .expect("file")
        .permissions()
        .mode();

    assert_eq!(mode & 0o077, 0);
}

#[test]
fn a_symlink_planted_at_the_temporary_record_is_not_followed() {
    let dir = scratch("planted-temp");
    std::fs::create_dir(&dir).expect("dir");
    let victim = dir.with_extension("victim");
    std::fs::write(&victim, "keep").expect("victim");
    std::os::unix::fs::symlink(&victim, dir.join("111.json.tmp")).expect("symlink");

    HeldJournal::at(dir, unit_scope(), 111)
        .record(&held(&[37], &[]), &[])
        .expect_err("the planted symlink is refused");

    assert_eq!(std::fs::read_to_string(&victim).expect("victim"), "keep");
}

#[test]
fn a_symlinked_record_is_never_read_as_held_input() {
    let dir = scratch("planted-record");
    let elsewhere = scratch("planted-source");
    HeldJournal::at(elsewhere.clone(), unit_scope(), 111)
        .record(&held(&[37], &[1]), &[])
        .expect("a real record elsewhere");
    std::fs::create_dir(&dir).expect("dir");
    std::os::unix::fs::symlink(elsewhere.join("111.json"), dir.join("111.json")).expect("symlink");

    let found = HeldJournal::at(dir, unit_scope(), 222).stale_entries(&dead);

    assert!(found.is_empty());
}
