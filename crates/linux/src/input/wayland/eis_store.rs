//! The portal and permission store owners, resolved before a session or grant
//! is read: any session client can claim a well-known name, so each call
//! activates an installed service when needed and pins its unique bus name.

use std::collections::HashMap;

use agent_desktop_core::{AdapterError, Deadline};
use zbus::Connection;
use zbus::zvariant::OwnedValue;

use super::{
    BUS_DAEMON, BUS_PATH, NOT_FOUND, STORE_PATH, STORE_SERVICE, STORE_TABLE, bus_error, within,
};

const NAME_HAS_NO_OWNER: &str = "org.freedesktop.DBus.Error.NameHasNoOwner";

/// Resolves the unique bus owner of `service`, activating it on demand when
/// the bus reports `NameHasNoOwner`.
pub(super) async fn resolve_service_owner(
    connection: &Connection,
    service: &str,
    what: &str,
) -> Result<String, AdapterError> {
    match get_name_owner(connection, service).await {
        Ok(owner) => Ok(owner),
        Err(zbus::Error::MethodError(name, _, _)) if name.as_str() == NAME_HAS_NO_OWNER => {
            connection
                .call_method(
                    Some(BUS_DAEMON),
                    BUS_PATH,
                    Some(BUS_DAEMON),
                    "StartServiceByName",
                    &(service, 0u32),
                )
                .await
                .map_err(|error| bus_error(what, &error))?;
            get_name_owner(connection, service)
                .await
                .map_err(|error| bus_error(what, &error))
        }
        Err(error) => Err(bus_error(what, &error)),
    }
}

async fn get_name_owner(connection: &Connection, service: &str) -> Result<String, zbus::Error> {
    connection
        .call_method(
            Some(BUS_DAEMON),
            BUS_PATH,
            Some(BUS_DAEMON),
            "GetNameOwner",
            &(service,),
        )
        .await?
        .body()
        .deserialize()
}

/// Whether `data` carries an xdg-desktop-portal `(suv)` restore tuple with a
/// non-empty backend vendor identifier.
fn has_restore_data(data: OwnedValue) -> bool {
    let mut current: zbus::zvariant::Value<'_> = data.into();
    while let zbus::zvariant::Value::Value(inner) = current {
        current = *inner;
    }
    matches!(
        current,
        zbus::zvariant::Value::Structure(structure)
            if matches!(
                structure.fields(),
                [
                    zbus::zvariant::Value::Str(vendor),
                    zbus::zvariant::Value::U32(_),
                    _,
                ] if !vendor.is_empty()
            )
    )
}

/// Whether a `PermissionStore.Lookup` reply carries an active host grant
/// (`permissions[""]` includes `"yes"`) and valid `(suv)` restore data.
fn reply_grants_host(permissions: &HashMap<String, Vec<String>>, data: OwnedValue) -> bool {
    permissions
        .get("")
        .is_some_and(|entries| entries.iter().any(|entry| entry == "yes"))
        && has_restore_data(data)
}

/// Whether `token` is granted, answered by the store's pinned unique owner.
/// Verifies the store owner belongs to the current session user, pins its
/// unique bus name, and validates the returned permission map and restore data.
pub(super) fn holds(
    connection: &Connection,
    token: &str,
    deadline: Deadline,
) -> Result<bool, AdapterError> {
    within(deadline, async {
        let owner = resolve_service_owner(connection, STORE_SERVICE, "permission store").await?;
        let uid: u32 = connection
            .call_method(
                Some(BUS_DAEMON),
                BUS_PATH,
                Some(BUS_DAEMON),
                "GetConnectionUnixUser",
                &(owner.as_str(),),
            )
            .await
            .map_err(|error| bus_error("permission store", &error))?
            .body()
            .deserialize()
            .map_err(|error| bus_error("permission store", &error))?;
        if uid != rustix::process::getuid().as_raw() {
            return Ok(false);
        }
        let proxy = zbus::Proxy::new(connection, owner.as_str(), STORE_PATH, STORE_SERVICE)
            .await
            .map_err(|error| bus_error("permission store", &error))?;
        match proxy.call_method("Lookup", &(STORE_TABLE, token)).await {
            Ok(reply) => {
                let (permissions, data): (HashMap<String, Vec<String>>, OwnedValue) = reply
                    .body()
                    .deserialize()
                    .map_err(|error| bus_error("permission store", &error))?;
                Ok(reply_grants_host(&permissions, data))
            }
            Err(zbus::Error::MethodError(name, _, _)) if name.as_str() == NOT_FOUND => Ok(false),
            Err(error) => Err(bus_error("permission store", &error)),
        }
    })
}
