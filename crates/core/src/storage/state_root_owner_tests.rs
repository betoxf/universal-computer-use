use super::*;
use crate::refs::refs_test_support::TempDir;
use crate::storage::private_file_ops::{PrivateFileOps, with_test_ops_override};
use std::io::{Error, ErrorKind};
use std::rc::Rc;

enum Owner {
    Mine,
    Foreign,
    Unknown,
}

struct StubOwner(Owner);

impl PrivateFileOps for StubOwner {
    fn directory_owned_by_current_user(
        &self,
        _path: &Path,
        _meta: &std::fs::Metadata,
    ) -> std::io::Result<bool> {
        match self.0 {
            Owner::Mine => Ok(true),
            Owner::Foreign => Ok(false),
            Owner::Unknown => Err(Error::new(ErrorKind::PermissionDenied, "owner unreadable")),
        }
    }
}

fn preflight(owner: Owner, root: PathBuf) -> Result<(), AppError> {
    with_test_ops_override(Rc::new(StubOwner(owner)), || {
        validate_state_root_env_value(false, Some(root), directory_owned_by_current_user)
    })
}

#[test]
fn the_installed_owner_check_decides_whether_an_existing_state_root_is_accepted() {
    let dir = TempDir::new();

    assert!(preflight(Owner::Mine, dir.path().to_path_buf()).is_ok());
    let foreign = preflight(Owner::Foreign, dir.path().to_path_buf()).unwrap_err();
    assert_eq!(foreign.code(), "INVALID_ARGS");
    assert!(foreign.to_string().contains("owned by a different user"));
}

#[test]
fn an_owner_that_cannot_be_read_refuses_the_state_root_and_says_why() {
    let dir = TempDir::new();

    let error = preflight(Owner::Unknown, dir.path().to_path_buf()).unwrap_err();

    assert_eq!(error.code(), "INVALID_ARGS");
    assert!(error.to_string().contains("Cannot verify the owner"));
    assert!(error.to_string().contains("owner unreadable"));
}

#[test]
fn parent_traversal_in_a_private_parent_is_refused_on_every_platform() {
    let dir = TempDir::new();
    let escaping = dir.path().join("a").join("..").join("..").join("escaped");

    let error =
        crate::storage::private_file_parent::ensure_private_portable(&escaping).unwrap_err();

    assert!(error.to_string().contains("parent traversal"), "{error}");
}
