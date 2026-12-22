use super::{RuntimeTextStore, named_stem};

fn store(name: &str) -> (RuntimeTextStore, std::path::PathBuf) {
    let path =
        crate::system::test_support::scratch_dir::ScratchDir::new(&format!("ad-names-{name}"))
            .into_path()
            .join("store");
    (RuntimeTextStore::at(path.clone()), path)
}

#[test]
fn a_remembered_name_comes_back_for_the_same_bus_and_instance_only() {
    let (names, dir) = store("round");
    names.remember(
        &named_stem(":1.42", "0123456789abcdef0123456789abcdef:1"),
        "QtApp",
    );
    assert_eq!(
        names
            .recall(&named_stem(":1.42", "0123456789abcdef0123456789abcdef:1"))
            .as_deref(),
        Some("QtApp")
    );
    assert_eq!(
        names.recall(&named_stem(":1.42", "0123456789abcdef0123456789abcdef:2")),
        None
    );
    assert_eq!(
        names.recall(&named_stem(":1.43", "0123456789abcdef0123456789abcdef:1")),
        None
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_new_name_for_a_reused_bus_name_replaces_the_old_one() {
    let (names, dir) = store("replace");
    let stem = named_stem(":1.42", "0123456789abcdef0123456789abcdef:1");
    names.remember(&stem, "First");
    names.remember(&stem, "Second");
    assert_eq!(names.recall(&stem).as_deref(), Some("Second"));
    let _ = std::fs::remove_dir_all(dir);
}

fn runtime(name: &str, mode: u32) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir =
        crate::system::test_support::scratch_dir::ScratchDir::new(&format!("ad-subdir-{name}"))
            .into_path();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).expect("the mode");
    dir
}

#[test]
fn runtime_stores_live_only_in_a_runtime_directory_private_to_this_user() {
    use super::runtime_subdir_in;
    let private = runtime("private", 0o700);
    assert_eq!(
        runtime_subdir_in(Some(private.clone().into_os_string()), "store"),
        Some(private.join("store"))
    );
    for (name, mode) in [("open", 0o777), ("group", 0o750)] {
        let shared = runtime(name, mode);
        assert_eq!(
            runtime_subdir_in(Some(shared.into_os_string()), "store"),
            None
        );
    }
    let link = private.with_file_name(format!("ad-subdir-link-{}", std::process::id()));
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(&private, &link).expect("the symlink");
    assert_eq!(
        runtime_subdir_in(Some(link.into_os_string()), "store"),
        None
    );
    assert_eq!(runtime_subdir_in(Some("relative".into()), "store"), None);
    assert_eq!(runtime_subdir_in(None, "store"), None);
}

#[test]
fn a_symlinked_entry_is_never_read_back() {
    let (names, dir) = store("planted");
    let (elsewhere, source) = store("planted-source");
    let instance = "0123456789abcdef0123456789abcdef:1";
    let stem = named_stem(":1.42", instance);
    elsewhere.remember(&stem, "Planted");
    std::fs::create_dir(&dir).expect("dir");
    std::os::unix::fs::symlink(source.join(&stem), dir.join(&stem)).expect("symlink");
    assert_eq!(names.recall(&stem), None);
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(source);
}
