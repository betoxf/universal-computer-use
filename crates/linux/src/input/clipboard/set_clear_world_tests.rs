use super::*;
use std::os::unix::fs::{MetadataExt, PermissionsExt};

fn mode_of(path: &Path) -> u32 {
    fs::metadata(path)
        .expect("the scratch path")
        .permissions()
        .mode()
        & 0o777
}

fn uid_of(path: &Path) -> u32 {
    fs::metadata(path).expect("the scratch path").uid()
}

#[test]
fn the_world_root_is_the_private_directory_it_created_and_it_is_removed_on_drop() {
    let world = World::new("private-root");
    let root = world.root.clone();
    let euid = rustix::process::geteuid().as_raw();
    assert_eq!(mode_of(&root), 0o700, "the scratch root must stay private");
    assert_eq!(uid_of(&root), euid, "the scratch root belongs to this user");
    assert_eq!(world.records.parent(), Some(root.as_path()));
    assert_eq!(
        mode_of(&world.records),
        0o700,
        "the records must be private"
    );
    assert_eq!(uid_of(&world.records), euid);
    drop(world);
    assert!(!root.exists(), "the world removes its scratch root on drop");
}
