use agent_desktop_core::{AdapterError, Deadline};

use super::surface_read::{finish, prepare};

/// Reads the `AXURL` link destination as a string.
pub(crate) fn url(
    element: &super::AXElement,
    deadline: Deadline,
) -> Result<Option<String>, AdapterError> {
    prepare(element, deadline)?;
    finish(
        super::properties::attributes::copy_url_attr_result(element, "AXURL", deadline),
        "AXURL",
        deadline,
    )
}
