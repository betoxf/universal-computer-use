use crate::system::app::app_names::{RuntimeTextStore, instance_stem};

fn store(name: &str) -> (RuntimeTextStore, std::path::PathBuf) {
    let dir = crate::system::test_support::scratch_dir::ScratchDir::new(&format!("ad-ids-{name}"))
        .into_path();
    (RuntimeTextStore::at(dir.clone()), dir)
}

#[test]
fn a_remembered_id_comes_back_for_the_same_client_and_instance_only() {
    let (ids, dir) = store("round");
    ids.remember(
        &instance_stem(0x40_0003, "0123456789abcdef0123456789abcdef:1"),
        "w-1.3-a",
    );
    assert_eq!(
        ids.recall(&instance_stem(
            0x40_0003,
            "0123456789abcdef0123456789abcdef:1"
        ))
        .as_deref(),
        Some("w-1.3-a")
    );
    assert_eq!(
        ids.recall(&instance_stem(
            0x40_0003,
            "0123456789abcdef0123456789abcdef:2"
        )),
        None
    );
    assert_eq!(
        ids.recall(&instance_stem(
            0x40_0004,
            "0123456789abcdef0123456789abcdef:1"
        )),
        None
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_new_id_for_a_reused_client_replaces_the_old_one() {
    let (ids, dir) = store("replace");
    let stem = instance_stem(7, "0123456789abcdef0123456789abcdef:1");
    ids.remember(&stem, "w-1.3-a");
    ids.remember(&stem, "w-1.3-b");
    assert_eq!(ids.recall(&stem).as_deref(), Some("w-1.3-b"));
    let _ = std::fs::remove_dir_all(dir);
}
