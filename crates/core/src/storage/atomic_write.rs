use std::path::Path;

pub(super) struct AtomicWrite {
    pub(super) durable: bool,
    pub(super) ensure_parent: fn(&Path) -> std::io::Result<()>,
    pub(super) sync_parent: fn(&Path) -> std::io::Result<()>,
    pub(super) validate_destination: fn(&Path) -> std::io::Result<()>,
}

pub(super) const PRIVATE_WRITE: AtomicWrite = AtomicWrite {
    durable: true,
    ensure_parent: crate::storage::private_file_parent::ensure_private_portable,
    sync_parent: super::private_file::sync_directory,
    validate_destination: super::private_file::validate_private_destination,
};

pub(super) const USER_WRITE: AtomicWrite = AtomicWrite {
    durable: true,
    ensure_parent: crate::storage::private_file_parent::ensure_user,
    sync_parent: super::private_file::sync_user_directory,
    validate_destination: super::private_file::validate_user_destination,
};
