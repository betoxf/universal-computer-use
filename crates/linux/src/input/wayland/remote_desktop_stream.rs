use agent_desktop_core::{AdapterError, Deadline};
use zbus::zvariant::OwnedObjectPath;

use super::{PROPERTIES, RemoteDesktop, SESSION_INTERFACE};
use crate::system::within;

const SCREEN_CAST: &str = "org.gnome.Mutter.ScreenCast";
const SCREEN_CAST_PATH: &str = "/org/gnome/Mutter/ScreenCast";
const SCREEN_CAST_SESSION: &str = "org.gnome.Mutter.ScreenCast.Session";

impl RemoteDesktop {
    /// Links a screen-cast stream of the monitor on `connector` to the created
    /// session, which is what lets the pointer move to an absolute position.
    pub(crate) fn attach_stream(
        &mut self,
        connector: &str,
        deadline: Deadline,
    ) -> Result<(), AdapterError> {
        let path = self.session_path()?.to_owned();
        let stream = within(deadline, async {
            let id: zbus::zvariant::OwnedValue = self
                .connection
                .call_method(
                    Some(self.service()),
                    path.as_str(),
                    Some(PROPERTIES),
                    "Get",
                    &(SESSION_INTERFACE, "SessionId"),
                )
                .await
                .map_err(|error| self.failed(&error))?
                .body()
                .deserialize()
                .map_err(|error| self.failed(&error))?;
            let id = String::try_from(id).map_err(|_| AdapterError::internal("no session id"))?;
            let mut options: std::collections::HashMap<&str, zbus::zvariant::Value<'_>> =
                std::collections::HashMap::new();
            options.insert("remote-desktop-session-id", id.as_str().into());
            let cast: OwnedObjectPath = self
                .connection
                .call_method(
                    Some(SCREEN_CAST),
                    SCREEN_CAST_PATH,
                    Some(SCREEN_CAST),
                    "CreateSession",
                    &(options,),
                )
                .await
                .map_err(|error| self.failed(&error))?
                .body()
                .deserialize()
                .map_err(|error| self.failed(&error))?;
            let none: std::collections::HashMap<&str, zbus::zvariant::Value<'_>> =
                std::collections::HashMap::new();
            self.connection
                .call_method(
                    Some(SCREEN_CAST),
                    cast.as_str(),
                    Some(SCREEN_CAST_SESSION),
                    "RecordMonitor",
                    &(connector, none),
                )
                .await
                .map_err(|error| self.failed(&error))?
                .body()
                .deserialize::<OwnedObjectPath>()
                .map_err(|error| self.failed(&error))
        });
        self.stream = Some((
            connector.to_owned(),
            stream.map_err(|error| self.forget_on_timeout(error))?,
        ));
        Ok(())
    }
}
