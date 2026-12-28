use agent_desktop_core::{AdapterError, Deadline};
use zbus::Connection;
use zbus::zvariant::OwnedObjectPath;

use super::{Described, Hit, NodeSource};
use crate::system::{ACCESSIBLE_INTERFACE, within};
use crate::tree::element::child_view::{is_child_at_own_index, presented_children};
use crate::tree::placement::extents::has_no_geometry;
use crate::tree::properties::absence::parent_address;
use crate::tree::properties::node_read::{call, is_null_object, read_name};
use crate::tree::surfaces::window_extents::{WINDOW_COORDINATES, read_component_extents_async};
use crate::tree::vocabulary::states::{SHOWING, StateBits};
use crate::tree::{AtspiElement, COMPONENT_INTERFACE, Extents};

/// The bus behind a descent. Every call races the deadline.
/// L41-25: Qt uses screen reads translated by the calibrated window origin.
pub(crate) struct BusNodes<'a> {
    pub(crate) connection: &'a Connection,
    pub(crate) deadline: Deadline,
    pub(crate) screen_origin: Option<(i32, i32)>,
}

fn named(bus: String, path: String, owner: &AtspiElement) -> Hit {
    if is_null_object(&bus, &path) {
        Hit::Null
    } else {
        Hit::Object(AtspiElement::new(bus, path, owner.pid()))
    }
}

impl BusNodes<'_> {
    async fn is_showing(&self, node: &AtspiElement) -> Result<bool, AdapterError> {
        let reply = call(self.connection, node, ACCESSIBLE_INTERFACE, "GetState", &()).await;
        match reply.and_then(|message| message.body().deserialize::<Vec<u32>>()) {
            Ok(words) => Ok(StateBits::new(&words).has(SHOWING)),
            Err(error) if crate::system::is_connection_failure(&error) => {
                Err(crate::system::classify(&error))
            }
            Err(_) => Ok(true),
        }
    }
}

impl NodeSource for BusNodes<'_> {
    fn at_point(&mut self, from: &AtspiElement, point: (i32, i32)) -> Result<Hit, AdapterError> {
        let (point, coordinates) = if let Some(origin) = self.screen_origin {
            let Some(point) = point
                .0
                .checked_add(origin.0)
                .zip(point.1.checked_add(origin.1))
            else {
                return Ok(Hit::Failed);
            };
            (point, 0)
        } else {
            (point, WINDOW_COORDINATES)
        };
        within(self.deadline, async {
            if !crate::tree::properties::interface_reads::supports(
                self.connection,
                from,
                COMPONENT_INTERFACE,
            )
            .await
            .unwrap_or(false)
            {
                return Ok(Hit::Failed);
            }
            let reply = call(
                self.connection,
                from,
                COMPONENT_INTERFACE,
                "GetAccessibleAtPoint",
                &(point.0, point.1, coordinates),
            )
            .await;
            let Ok(message) = reply else {
                return Ok(Hit::Failed);
            };
            Ok(
                match message.body().deserialize::<(String, OwnedObjectPath)>() {
                    Ok((bus, path)) => named(bus, path.to_string(), from),
                    Err(_) => Hit::Failed,
                },
            )
        })
    }

    fn verified_parent(
        &mut self,
        node: &AtspiElement,
    ) -> Result<Option<AtspiElement>, AdapterError> {
        within(self.deadline, async {
            let Some((bus, path)) = parent_address(self.connection, node).await else {
                return Ok(None);
            };
            let Hit::Object(parent) = named(bus, path, node) else {
                return Ok(None);
            };
            let Ok((children, whole)) = presented_children(self.connection, &parent).await else {
                return Ok(None);
            };
            let listed = children
                .iter()
                .any(|(bus, path)| bus == node.bus_name() && path == node.path());
            let proven = listed
                || (!whole
                    && is_child_at_own_index(self.connection, &parent, node)
                        .await
                        .unwrap_or(false));
            Ok(proven.then_some(parent))
        })
    }

    fn children(&mut self, node: &AtspiElement) -> Result<Option<Vec<AtspiElement>>, AdapterError> {
        within(self.deadline, async {
            Ok(presented_children(self.connection, node)
                .await
                .ok()
                .map(|(children, _)| {
                    children
                        .into_iter()
                        .map(|(bus, path)| AtspiElement::new(bus, path, node.pid()))
                        .collect()
                }))
        })
    }

    fn describe(&mut self, node: &AtspiElement) -> Result<Described, AdapterError> {
        within(self.deadline, async {
            let role = call(
                self.connection,
                node,
                ACCESSIBLE_INTERFACE,
                "GetRoleName",
                &(),
            )
            .await
            .ok()
            .and_then(|message| message.body().deserialize::<String>().ok())
            .filter(|role| !role.is_empty());
            let name = read_name(self.connection, node)
                .await
                .flatten()
                .filter(|name| !name.is_empty());
            let coordinates = if self.screen_origin.is_some() {
                0
            } else {
                WINDOW_COORDINATES
            };
            let without_component = match crate::tree::properties::interface_reads::supports(
                self.connection,
                node,
                COMPONENT_INTERFACE,
            )
            .await
            {
                Ok(supported) => !supported,
                Err(error) if crate::system::is_connection_failure(&error) => {
                    return Err(crate::system::classify(&error));
                }
                Err(_) => false,
            };
            let component_extents = if without_component {
                None
            } else {
                read_component_extents_async(self.connection, node, coordinates).await?
            };
            let window_extents = component_extents.and_then(|rect| match self.screen_origin {
                Some(origin) => {
                    crate::tree::placement::calibrate::window_point(origin, (rect.x, rect.y))
                        .map(|(x, y)| Extents { x, y, ..rect })
                }
                None => Some(rect),
            });
            let groups = window_extents.is_none_or(has_no_geometry);
            let not_showing = groups && !self.is_showing(node).await?;
            Ok(Described {
                role,
                name,
                window_extents,
                without_component,
                not_showing,
            })
        })
    }
}
