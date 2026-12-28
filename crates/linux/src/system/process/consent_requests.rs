//! The portal request parent on the session bus: which requests are pending,
//! and which of them this process started.

use crate::system::NAME_HAS_NO_OWNER;

pub(super) const PORTAL_REQUEST_PATH: &str = "/org/freedesktop/portal/desktop/request";
const INTROSPECTABLE: &str = "org.freedesktop.DBus.Introspectable";
const UNKNOWN_OBJECT: &str = "org.freedesktop.DBus.Error.UnknownObject";
const SERVICE_UNKNOWN: &str = "org.freedesktop.DBus.Error.ServiceUnknown";

/// Whether D-Bus introspection XML at a parent path lists any child `<node>`.
pub(crate) fn introspection_has_children(xml: &str) -> bool {
    let Some(root_start) = xml.find("<node") else {
        return false;
    };
    let rest = &xml[root_start + 5..];
    let Some(tag_end) = rest.find('>') else {
        return false;
    };
    if rest[..tag_end].trim_end().ends_with('/') {
        return false;
    }
    let body = &rest[tag_end + 1..];
    body.contains("<node ")
        || body.contains("<node\t")
        || body.contains(
            "<node
",
        )
}

/// The request path's sender segment for a connection's unique bus name.
pub(super) fn request_sender(unique_name: &str) -> String {
    unique_name.trim_start_matches(':').replace('.', "_")
}

/// The `<node name="...">` children in introspection XML.
pub(super) fn introspection_child_names(xml: &str) -> Vec<String> {
    xml.split("<node name=\"")
        .skip(1)
        .filter_map(|part| part.split('"').next())
        .map(str::to_owned)
        .collect()
}

async fn request_parent_xml(
    connection: &zbus::Connection,
    service: &str,
) -> Result<Option<String>, zbus::Error> {
    match connection
        .call_method(
            Some(service),
            PORTAL_REQUEST_PATH,
            Some(INTROSPECTABLE),
            "Introspect",
            &(),
        )
        .await
    {
        Ok(reply) => Ok(Some(reply.body().deserialize()?)),
        Err(zbus::Error::MethodError(error, _, _))
            if error.as_str() == NAME_HAS_NO_OWNER
                || error.as_str() == UNKNOWN_OBJECT
                || error.as_str() == SERVICE_UNKNOWN =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// Whether `service` currently exports any active request object under
/// `/org/freedesktop/portal/desktop/request`.
pub(super) async fn has_pending_request(
    connection: &zbus::Connection,
    service: &str,
) -> Result<bool, zbus::Error> {
    Ok(request_parent_xml(connection, service)
        .await?
        .is_some_and(|xml| introspection_has_children(&xml)))
}

/// Whether `service` exports a request whose sender is `own_sender`: a portal
/// request this process started, such as a screenshot whose dialog the desktop
/// shell draws.
pub(super) async fn has_own_pending_request(
    connection: &zbus::Connection,
    service: &str,
    own_sender: &str,
) -> Result<bool, zbus::Error> {
    let Some(xml) = request_parent_xml(connection, service).await? else {
        return Ok(false);
    };
    Ok(introspection_child_names(&xml)
        .iter()
        .any(|name| name == own_sender))
}
