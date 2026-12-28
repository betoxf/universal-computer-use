//! The scripted applications and the registry of an accessibility seam,
//! served as `org.a11y.atspi` objects on a private accessibility bus.

use std::sync::{Arc, Mutex};

use zbus::Connection;
use zbus::connection::Builder;
use zbus::zvariant::OwnedObjectPath;

use crate::system::{REGISTRY_ROOT_PATH, REGISTRY_SERVICE};
use crate::tree::test_support::helpers::words;

const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const COMPONENT: &str = "org.a11y.atspi.Component";
const REGISTRY_PATH: &str = "/org/a11y/atspi/registry";
const APPLICATION_ROLE: u32 = 75;
const FRAME_ROLE: u32 = 23;

#[derive(Clone)]
pub(crate) struct ScriptedNode {
    pub(crate) name: String,
    pub(crate) role: u32,
    pub(crate) states: Vec<u32>,
    pub(crate) extents: (i32, i32, i32, i32),
    pub(crate) children: Vec<ScriptedNode>,
    pub(crate) actions: Vec<String>,
    pub(crate) grab: Grab,
    pub(crate) states_fail: bool,
}

/// What `Component.GrabFocus` does on a node: answer true and take the
/// focus, answer true and leave it, never answer, answer with an error, or
/// answer `NotSupported` with no message as GTK 4 does.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Grab {
    #[default]
    Ignored,
    Granted,
    Hangs,
    Refuses,
    Unsupported,
}

impl ScriptedNode {
    pub(crate) fn frame(name: &str, states: &[u32]) -> Self {
        Self {
            name: name.to_owned(),
            role: FRAME_ROLE,
            states: states.to_vec(),
            extents: (0, 0, 200, 100),
            children: Vec::new(),
            actions: Vec::new(),
            grab: Grab::Ignored,
            states_fail: false,
        }
    }

    pub(crate) fn at(mut self, extents: (i32, i32, i32, i32)) -> Self {
        self.extents = extents;
        self
    }
}

#[derive(Clone)]
pub(crate) struct ScriptedApp {
    pub(crate) name: String,
    pub(crate) frames: Vec<ScriptedNode>,
}

type States = Arc<Mutex<Vec<u32>>>;

struct Accessible {
    name: String,
    role: u32,
    states: States,
    children: Vec<(String, OwnedObjectPath)>,
    interfaces: Vec<String>,
    states_fail: bool,
}

#[zbus::interface(name = "org.a11y.atspi.Accessible")]
impl Accessible {
    #[zbus(property)]
    fn name(&self) -> String {
        self.name.clone()
    }

    #[zbus(property)]
    fn description(&self) -> String {
        String::new()
    }

    #[zbus(property)]
    fn child_count(&self) -> i32 {
        i32::try_from(self.children.len()).unwrap_or(i32::MAX)
    }

    #[zbus(property)]
    fn accessible_id(&self) -> String {
        String::new()
    }

    fn get_role(&self) -> u32 {
        self.role
    }

    fn get_role_name(&self) -> String {
        "scripted".to_owned()
    }

    fn get_state(&self) -> zbus::fdo::Result<Vec<u32>> {
        if self.states_fail {
            return Err(zbus::fdo::Error::Failed("state read failed".into()));
        }
        Ok(self.states.lock().expect("states").clone())
    }

    fn get_interfaces(&self) -> Vec<String> {
        self.interfaces.clone()
    }

    fn get_attributes(&self) -> std::collections::HashMap<String, String> {
        std::collections::HashMap::new()
    }

    fn get_children(&self) -> Vec<(String, OwnedObjectPath)> {
        self.children.clone()
    }
}

const ACTION: &str = "org.a11y.atspi.Action";
const SHOWING_WORD: usize = 0;
const SHOWING_BIT: u32 = 1 << 25;
const FOCUSED_BIT: u32 = 12;

/// An action interface whose `DoAction` hides what its node's children show,
/// the way a dismissal closes a popup.
struct Actions {
    names: Vec<String>,
    hides: Vec<States>,
}

#[zbus::interface(name = "org.a11y.atspi.Action")]
impl Actions {
    #[zbus(property, name = "NActions")]
    fn n_actions(&self) -> i32 {
        i32::try_from(self.names.len()).unwrap_or(i32::MAX)
    }

    fn get_name(&self, index: i32) -> String {
        usize::try_from(index)
            .ok()
            .and_then(|index| self.names.get(index).cloned())
            .unwrap_or_default()
    }

    fn do_action(&self, index: i32) -> bool {
        let known = usize::try_from(index).is_ok_and(|index| index < self.names.len());
        if known {
            for hidden in &self.hides {
                if let Some(word) = hidden.lock().expect("states").get_mut(SHOWING_WORD) {
                    *word &= !SHOWING_BIT;
                }
            }
        }
        known
    }
}

struct Geometry {
    extents: (i32, i32, i32, i32),
    grab: Grab,
    states: States,
}

#[zbus::interface(name = "org.a11y.atspi.Component")]
impl Geometry {
    fn get_extents(&self, _coordinates: u32) -> (i32, i32, i32, i32) {
        self.extents
    }

    async fn grab_focus(&self) -> zbus::fdo::Result<bool> {
        match self.grab {
            Grab::Ignored => Ok(true),
            Grab::Granted => {
                if let Some(word) = self.states.lock().expect("states").get_mut(0) {
                    *word |= 1 << FOCUSED_BIT;
                }
                Ok(true)
            }
            Grab::Hangs => std::future::pending().await,
            Grab::Refuses => Err(zbus::fdo::Error::Failed("the toolkit refused".into())),
            Grab::Unsupported => Err(zbus::fdo::Error::NotSupported(String::new())),
        }
    }
}

struct RegistryStub;

#[zbus::interface(name = "org.a11y.atspi.Registry")]
impl RegistryStub {
    fn register_event(&self, _event: &str, _properties: Vec<String>, _app: &str) {}
}

pub(crate) struct Launcher(pub(crate) String);

#[zbus::interface(name = "org.a11y.Bus")]
impl Launcher {
    fn get_address(&self) -> String {
        self.0.clone()
    }
}

fn object_path(path: &str) -> OwnedObjectPath {
    OwnedObjectPath::try_from(path.to_owned()).expect("a scripted path parses")
}

type Served = (String, Accessible, Option<Geometry>, Option<Actions>);

fn flatten(
    bus: &str,
    node: &ScriptedNode,
    path: String,
    counter: &mut usize,
    out: &mut Vec<Served>,
) -> States {
    let paths: Vec<String> = node
        .children
        .iter()
        .map(|_| {
            *counter += 1;
            format!("/scripted/{counter}")
        })
        .collect();
    let component = node.role != APPLICATION_ROLE;
    let mut interfaces = vec![ACCESSIBLE.to_owned()];
    if component {
        interfaces.push(COMPONENT.to_owned());
    }
    let states: States = Arc::new(Mutex::new(words(&node.states)));
    let slot = out.len();
    out.push((
        path,
        Accessible {
            name: node.name.clone(),
            role: node.role,
            states: Arc::clone(&states),
            children: paths
                .iter()
                .map(|child| (bus.to_owned(), object_path(child)))
                .collect(),
            interfaces,
            states_fail: node.states_fail,
        },
        component.then(|| Geometry {
            extents: node.extents,
            grab: node.grab,
            states: Arc::clone(&states),
        }),
        None,
    ));
    let mut shown = Vec::new();
    for (child, path) in node.children.iter().zip(paths) {
        shown.push(flatten(bus, child, path, counter, out));
    }
    if !node.actions.is_empty() {
        out[slot].1.interfaces.push(ACTION.to_owned());
        out[slot].3 = Some(Actions {
            names: node.actions.clone(),
            hides: shown,
        });
    }
    states
}

pub(crate) fn serve_app(address: &str, app: &ScriptedApp) -> (Connection, Vec<(String, String)>) {
    let connection = zbus::block_on(
        Builder::address(address)
            .expect("the accessibility address parses")
            .build(),
    )
    .expect("a scripted application connects");
    let bus = connection
        .unique_name()
        .expect("a unique name")
        .as_str()
        .to_owned();
    let root = ScriptedNode {
        name: app.name.clone(),
        role: APPLICATION_ROLE,
        states: Vec::new(),
        extents: (0, 0, 0, 0),
        children: app.frames.clone(),
        actions: Vec::new(),
        grab: Grab::Ignored,
        states_fail: false,
    };
    let mut served = Vec::new();
    flatten(
        &bus,
        &root,
        REGISTRY_ROOT_PATH.to_owned(),
        &mut 0,
        &mut served,
    );
    let frames = served
        .iter()
        .skip(1)
        .filter(|(_, accessible, _, _)| accessible.role == FRAME_ROLE)
        .map(|(path, _, _, _)| (bus.clone(), path.clone()))
        .collect();
    zbus::block_on(async {
        for (path, accessible, geometry, actions) in served {
            let server = connection.object_server();
            server.at(path.as_str(), accessible).await?;
            if let Some(geometry) = geometry {
                server.at(path.as_str(), geometry).await?;
            }
            if let Some(actions) = actions {
                server.at(path.as_str(), actions).await?;
            }
        }
        Ok::<(), zbus::Error>(())
    })
    .expect("the scripted tree is served");
    (connection, frames)
}

pub(crate) fn serve_registry(address: &str, apps: &[(String, String)]) -> Connection {
    let registry = Accessible {
        name: String::new(),
        role: APPLICATION_ROLE,
        states: States::default(),
        children: apps
            .iter()
            .map(|(bus, path)| (bus.clone(), object_path(path)))
            .collect(),
        interfaces: vec![ACCESSIBLE.to_owned()],
        states_fail: false,
    };
    zbus::block_on(async {
        Builder::address(address)
            .expect("the accessibility address parses")
            .name(REGISTRY_SERVICE)
            .expect("the registry name is valid")
            .serve_at(REGISTRY_PATH, RegistryStub)
            .expect("the registry interface registers")
            .serve_at(REGISTRY_ROOT_PATH, registry)
            .expect("the registry root registers")
            .build()
            .await
    })
    .expect("the registry serves the accessibility bus")
}
