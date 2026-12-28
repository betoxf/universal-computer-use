use crate::tree::test_support::helpers::p2p_pair;
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

use agent_desktop_core::{AdapterError, ErrorCode, Point, ProcessId, WindowInfo, WindowState};
use zbus::zvariant::OwnedObjectPath;
use zbus::{Connection, fdo};

use super::session::Shell;
use super::signal::Listening;
use crate::system::shell::light::LiveNodes;
use crate::system::shell::open::Opened;
use crate::system::shell::search::walk;
use crate::tree::vocabulary::states::{SHOWING, VISIBLE};

use super::stage::{
    BUS_NAME, DAEMON, DaemonFailure, Emission, Faults, Log, Node, SHELL, Stage, element,
};

struct Shared {
    stages: Vec<Stage>,
    by_reads: bool,
    clicks: usize,
    reads: usize,
    current: usize,
    unreadable_after_click: bool,
}

impl Shared {
    fn stage(&self) -> &Stage {
        &self.stages[self.current]
    }
}

type Handle = Arc<Mutex<Shared>>;

fn locked(shared: &Handle) -> std::sync::MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Accessible {
    path: String,
    shared: Handle,
}

impl Accessible {
    fn node(&self) -> fdo::Result<Node> {
        locked(&self.shared)
            .stage()
            .find(&self.path)
            .cloned()
            .ok_or_else(|| fdo::Error::UnknownObject(self.path.clone()))
    }
}

#[zbus::interface(name = "org.a11y.atspi.Accessible")]
impl Accessible {
    #[zbus(property)]
    fn name(&self) -> fdo::Result<String> {
        Ok(self.node()?.name)
    }

    #[zbus(property)]
    fn child_count(&self) -> fdo::Result<i32> {
        Ok(self.node()?.children.len() as i32)
    }

    fn get_children(&self) -> fdo::Result<Vec<(String, OwnedObjectPath)>> {
        let mut held = locked(&self.shared);
        if self.path == "/root" {
            if held.unreadable_after_click && held.clicks > 0 {
                return Err(fdo::Error::Failed(
                    "the shell tree could not be read".into(),
                ));
            }
            let position = if held.by_reads {
                held.reads
            } else {
                held.clicks
            };
            held.reads += 1;
            held.current = position.min(held.stages.len() - 1);
        }
        let stage = held.stage();
        let node = stage
            .find(&self.path)
            .ok_or_else(|| fdo::Error::UnknownObject(self.path.clone()))?;
        Ok(node
            .children
            .iter()
            .map(|at| {
                let path =
                    OwnedObjectPath::try_from(stage.nodes[*at].path.as_str()).expect("a path");
                (BUS_NAME.to_owned(), path)
            })
            .collect())
    }

    fn get_role(&self) -> fdo::Result<u32> {
        Ok(self.node()?.role)
    }

    fn get_state(&self) -> fdo::Result<Vec<u32>> {
        self.node()?;
        Ok(vec![(1 << SHOWING) | (1 << VISIBLE), 0])
    }

    fn get_interfaces(&self) -> fdo::Result<Vec<String>> {
        self.node()?;
        Ok(vec![
            "org.a11y.atspi.Accessible".to_owned(),
            "org.a11y.atspi.Component".to_owned(),
        ])
    }
}

struct Component {
    path: String,
    shared: Handle,
}

#[zbus::interface(name = "org.a11y.atspi.Component")]
impl Component {
    fn get_extents(&self, _coordinates: u32) -> fdo::Result<(i32, i32, i32, i32)> {
        let held = locked(&self.shared);
        let node = held
            .stage()
            .find(&self.path)
            .ok_or_else(|| fdo::Error::UnknownObject(self.path.clone()))?;
        let at = node.extents;
        Ok((at.x, at.y, at.width, at.height))
    }
}

struct Owners(Name, Name);

#[zbus::interface(name = "org.freedesktop.DBus")]
impl Owners {
    #[zbus(name = "GetNameOwner")]
    fn name_owner(&self, name: &str) -> fdo::Result<String> {
        let held = match name {
            "org.freedesktop.Notifications" => &self.0,
            "org.gnome.Shell" => &self.1,
            _ => return Err(fdo::Error::NameHasNoOwner(name.to_owned())),
        };
        Ok(held.lock().unwrap_or_else(PoisonError::into_inner).clone())
    }
}

type Name = Arc<Mutex<String>>;

pub(crate) fn daemon_pair(owner: &Name, shell: &Name) -> (Connection, Connection) {
    let owners = Owners(Arc::clone(owner), Arc::clone(shell));
    p2p_pair(|builder| {
        builder
            .serve_at("/org/freedesktop/DBus", owners)
            .expect("the bus object")
    })
}

pub(crate) struct Rig {
    pub(crate) log: Log,
    shared: Handle,
    tree: Connection,
    _tree_server: Connection,
    pub(crate) owner: Arc<Mutex<String>>,
    daemon: Connection,
    emitter: Connection,
    pub(crate) opened: Opened,
    pub(crate) showing: Cell<bool>,
    pub(crate) faults: Faults,
    pub(crate) on_click: RefCell<Vec<Emission>>,
    pub(crate) after_subscribe: RefCell<Vec<Emission>>,
    pub(crate) owner_after_click: RefCell<Option<String>>,
}

impl Rig {
    pub(crate) fn new(log: &Log, stages: Vec<Stage>) -> Self {
        let paths: BTreeSet<String> = stages
            .iter()
            .flat_map(|stage| stage.nodes.iter().map(|node| node.path.clone()))
            .collect();
        let shared: Handle = Arc::new(Mutex::new(Shared {
            stages,
            by_reads: false,
            clicks: 0,
            reads: 0,
            current: 0,
            unreadable_after_click: false,
        }));
        let serving = Arc::clone(&shared);
        let (tree, tree_server) = p2p_pair(move |mut builder| {
            for path in &paths {
                builder = builder
                    .serve_at(
                        zbus::zvariant::ObjectPath::try_from(path.clone()).expect("a path"),
                        Accessible {
                            path: path.clone(),
                            shared: Arc::clone(&serving),
                        },
                    )
                    .expect("an accessible")
                    .serve_at(
                        zbus::zvariant::ObjectPath::try_from(path.clone()).expect("a path"),
                        Component {
                            path: path.clone(),
                            shared: Arc::clone(&serving),
                        },
                    )
                    .expect("a component");
            }
            builder
        });
        let owner = Arc::new(Mutex::new(DAEMON.to_owned()));
        let shell = Arc::new(Mutex::new(SHELL.to_owned()));
        let (daemon, emitter) = daemon_pair(&owner, &shell);
        Self {
            log: Rc::clone(log),
            shared,
            tree,
            _tree_server: tree_server,
            owner,
            daemon,
            emitter,
            opened: Opened::Opened,
            showing: Cell::new(false),
            faults: Faults::default(),
            on_click: RefCell::new(Vec::new()),
            after_subscribe: RefCell::new(Vec::new()),
            owner_after_click: RefCell::new(None),
        }
    }

    pub(crate) fn staged_by_reads(self) -> Self {
        locked(&self.shared).by_reads = true;
        self
    }

    pub(crate) fn adopted(mut self) -> Self {
        self.opened = Opened::Adopted;
        self.showing.set(true);
        self
    }

    pub(crate) fn clicks(&self) -> Vec<String> {
        self.log
            .borrow()
            .iter()
            .filter_map(|line| line.strip_prefix("click:").map(str::to_owned))
            .collect()
    }

    fn note(&self, line: impl Into<String>) {
        self.log.borrow_mut().push(line.into());
    }

    pub(crate) fn emit(&self, sender: &str, member: &str, id: u32) {
        let message = zbus::Message::signal(
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            member,
        )
        .expect("a signal")
        .sender(sender)
        .expect("a sender")
        .build(&(id, "key"))
        .expect("a body");
        zbus::block_on(self.emitter.send(&message)).expect("sent");
    }

    pub(crate) fn shell(&self) -> Shell<'_> {
        locked(&self.shared).unreadable_after_click = self.faults.read_after_click;
        Shell {
            daemon: Box::new(|_| {
                let daemon = match &self.faults.daemon {
                    Some(DaemonFailure::Absent) => "absent",
                    Some(DaemonFailure::Unsupported) => "unsupported",
                    None => return Ok(()),
                };
                Err(AdapterError::new(
                    ErrorCode::PlatformNotSupported,
                    "The notification service cannot be used",
                )
                .with_details(serde_json::json!({ "daemon": daemon })))
            }),
            read: Box::new(|deadline| {
                self.note("read");
                walk(
                    &LiveNodes::new(self.tree.clone(), deadline),
                    &element("/root"),
                    deadline,
                    &|_| false,
                )
            }),
            listen: Box::new(|deadline| {
                self.note("subscribe");
                if self.faults.no_listener {
                    return Err(AdapterError::new(ErrorCode::Internal, "no session bus"));
                }
                let listening = Listening::open(&self.daemon, deadline)?;
                for emission in self.after_subscribe.borrow().iter() {
                    self.emit(emission.sender, "ActionInvoked", emission.id);
                }
                if !self.after_subscribe.borrow().is_empty() {
                    std::thread::sleep(std::time::Duration::from_millis(150));
                }
                Ok(listening)
            }),
            showing: Box::new(|_| {
                self.note("showing");
                Ok(self.showing.get())
            }),
            open: Box::new(|_, _| {
                self.note("open");
                self.showing.set(true);
                if self.faults.open || self.faults.window_info {
                    let message = if self.faults.window_info {
                        "window info could not be read"
                    } else {
                        "the list never showed"
                    };
                    return Err(AdapterError::timeout(message).with_details(
                        serde_json::json!({"surface_opened_by_call": self.opened == Opened::Opened}),
                    ));
                }
                let window = WindowInfo {
                    id: "w".to_owned(),
                    title: String::new(),
                    app: String::new(),
                    pid: ProcessId::new(1),
                    process_instance: None,
                    bounds: None,
                    state: WindowState::default(),
                };
                Ok((window, self.opened))
            }),
            close: Box::new(|lease| {
                self.note("close");
                if lease.deadline().is_expired() {
                    return Err(AdapterError::timeout("the close ran on a spent deadline"));
                }
                if !self.faults.close_sticks {
                    self.showing.set(false);
                }
                Ok(())
            }),
            click: Box::new(|node, _, _| {
                self.note(format!("click:{}", node.path()));
                if self.faults.click {
                    return Err(AdapterError::new(
                        ErrorCode::ActionFailed,
                        "the click failed",
                    ));
                }
                let clicks = locked(&self.shared).clicks;
                if self
                    .faults
                    .click_refused_from
                    .is_some_and(|from| clicks >= from)
                {
                    return Err(AdapterError::new(
                        ErrorCode::ActionFailed,
                        "the click was refused before anything was sent",
                    )
                    .with_disposition(agent_desktop_core::DeliverySemantics::not_delivered()));
                }
                locked(&self.shared).clicks += 1;
                if let Some(owner) = self.owner_after_click.borrow().as_ref() {
                    *self.owner.lock().unwrap_or_else(PoisonError::into_inner) = owner.clone();
                }
                for emission in self.on_click.borrow().iter() {
                    self.emit(emission.sender, "ActionInvoked", emission.id);
                }
                Ok(Point { x: 0.0, y: 0.0 })
            }),
        }
    }
}
