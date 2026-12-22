use std::cell::RefCell;
use std::rc::Rc;

use agent_desktop_core::{AdapterError, Deadline, ErrorCode, InteractionLease};

use super::peer::Rig;
use super::session::Shell;

use crate::system::shell::light::Light;
use crate::system::shell::search::{Visit, Walk};
use crate::tree::vocabulary::role_numbers::{LABEL, NOTIFICATION, PUSH_BUTTON};
use crate::tree::{AtspiElement, Extents};

const PANEL: u32 = 39;
pub(crate) const BUS_NAME: &str = ":1.1";
pub(crate) const DAEMON: &str = ":1.9";
pub(crate) const SHELL: &str = ":1.40";

pub(crate) type Log = Rc<RefCell<Vec<String>>>;

pub(crate) fn log() -> Log {
    Rc::new(RefCell::new(Vec::new()))
}

pub(crate) fn lease(millis: u64) -> InteractionLease {
    InteractionLease::guarded(Deadline::after(millis).expect("a deadline"), ()).expect("a lease")
}

pub(crate) fn element(path: &str) -> AtspiElement {
    AtspiElement::new(BUS_NAME, path, 1)
}

pub(crate) struct Spec {
    pub(crate) app: &'static str,
    pub(crate) title: &'static str,
    pub(crate) body: Option<&'static str>,
    pub(crate) time: Option<&'static str>,
    pub(crate) actions: Vec<&'static str>,
    pub(crate) expanded: bool,
    pub(crate) object: Option<&'static str>,
    pub(crate) buttons: usize,
}

pub(crate) fn spec(app: &'static str, title: &'static str) -> Spec {
    Spec {
        app,
        title,
        body: None,
        time: None,
        actions: Vec::new(),
        expanded: false,
        object: None,
        buttons: 2,
    }
}

impl Spec {
    pub(crate) fn body(mut self, body: &'static str) -> Self {
        self.body = Some(body);
        self
    }

    pub(crate) fn time(mut self, time: &'static str) -> Self {
        self.time = Some(time);
        self
    }

    pub(crate) fn actions(mut self, actions: &[&'static str]) -> Self {
        self.actions = actions.to_vec();
        self
    }

    pub(crate) fn expanded(mut self) -> Self {
        self.expanded = true;
        self
    }

    pub(crate) fn object(mut self, key: &'static str) -> Self {
        self.object = Some(key);
        self
    }

    pub(crate) fn header_buttons(mut self, count: usize) -> Self {
        self.buttons = count;
        self
    }
}

const LAID_OUT: Extents = Extents {
    x: 100,
    y: 100,
    width: 50,
    height: 20,
};
const HIDDEN: Extents = Extents {
    x: i32::MIN,
    y: i32::MIN,
    width: -1,
    height: -1,
};

#[derive(Clone)]
pub(crate) struct Node {
    pub(crate) path: String,
    pub(crate) role: u32,
    pub(crate) name: String,
    pub(crate) extents: Extents,
    pub(crate) parent: Option<usize>,
    pub(crate) children: Vec<usize>,
}

#[derive(Clone, Default)]
pub(crate) struct Stage {
    pub(crate) nodes: Vec<Node>,
    pub(crate) vanished: Vec<String>,
}

impl Stage {
    fn add(
        &mut self,
        parent: Option<usize>,
        (role, name, path): (u32, &str, &str),
        extents: Extents,
    ) -> usize {
        let index = self.nodes.len();
        self.nodes.push(Node {
            path: path.to_owned(),
            role,
            name: name.to_owned(),
            extents,
            parent,
            children: Vec::new(),
        });
        if let Some(parent) = parent {
            self.nodes[parent].children.push(index);
        }
        index
    }

    pub(crate) fn rename(&mut self, from: &str, to: &str) {
        self.nodes
            .iter_mut()
            .filter(|node| node.name == from)
            .for_each(|node| node.name = to.to_owned());
    }

    pub(crate) fn rename_path(&mut self, path: &str, to: &str) {
        self.nodes
            .iter_mut()
            .filter(|node| node.path == path)
            .for_each(|node| node.name = to.to_owned());
    }

    pub(crate) fn walk(&self) -> Walk {
        let visits = self
            .nodes
            .iter()
            .map(|node| Visit {
                light: Light {
                    element: element(&node.path),
                    role: node.role,
                    name: node.name.clone(),
                    extents: Some(node.extents),
                    showing: true,
                    children: node
                        .children
                        .iter()
                        .map(|at| element(&self.nodes[*at].path))
                        .collect(),
                },
                parent: node.parent,
                children: node.children.clone(),
            })
            .collect();
        Walk {
            visits,
            complete: true,
        }
    }

    pub(crate) fn find(&self, path: &str) -> Option<&Node> {
        self.nodes
            .iter()
            .find(|node| node.path == path && !self.vanished.contains(&node.path))
    }
}

pub(crate) fn reading(specs: &[Spec]) -> Stage {
    let mut stage = Stage::default();
    let root = stage.add(None, (PANEL, "", "/root"), LAID_OUT);
    let mut keys: Vec<String> = Vec::new();
    for entry in specs {
        let base = format!("{}:{}", entry.app, entry.title);
        let twins = keys.iter().filter(|key| **key == base).count();
        keys.push(base.clone());
        let key = match (entry.object, twins) {
            (Some(object), _) => object.to_owned(),
            (None, 0) => base,
            (None, _) => format!("{base}#{}", twins + 1),
        };
        let at = |suffix: &str| wire(&format!("/{key}{suffix}"));
        let put = |stage: &mut Stage,
                   parent: usize,
                   role: u32,
                   name: &str,
                   suffix: &str,
                   extents: Extents| {
            stage.add(Some(parent), (role, name, &at(suffix)), extents)
        };
        let notification = put(&mut stage, root, NOTIFICATION, "", "", LAID_OUT);
        let header = put(&mut stage, notification, PANEL, "", "/header", LAID_OUT);
        let texts = put(&mut stage, header, PANEL, "", "/header/texts", LAID_OUT);
        put(&mut stage, texts, LABEL, entry.app, "/app", LAID_OUT);
        if let Some(time) = entry.time {
            put(&mut stage, texts, LABEL, time, "/time", LAID_OUT);
        }
        if entry.buttons >= 2 {
            put(&mut stage, header, PUSH_BUTTON, "", "/expand", LAID_OUT);
        }
        if entry.buttons >= 1 {
            put(&mut stage, header, PUSH_BUTTON, "", "/close", LAID_OUT);
        }
        let content = put(&mut stage, notification, PANEL, "", "/content", LAID_OUT);
        put(&mut stage, content, LABEL, entry.title, "/title", LAID_OUT);
        if let Some(body) = entry.body {
            let boxed = put(&mut stage, content, PANEL, "", "/body_box", LAID_OUT);
            put(&mut stage, boxed, LABEL, body, "/body", LAID_OUT);
        }
        if !entry.actions.is_empty() {
            let row = put(&mut stage, notification, PANEL, "", "/actions", LAID_OUT);
            for action in &entry.actions {
                let extents = if entry.expanded { LAID_OUT } else { HIDDEN };
                let suffix = format!("/act/{action}");
                let button = put(&mut stage, row, PUSH_BUTTON, action, &suffix, extents);
                put(
                    &mut stage,
                    button,
                    LABEL,
                    action,
                    &format!("{suffix}/label"),
                    extents,
                );
            }
        }
    }
    stage.add(Some(root), (PUSH_BUTTON, "", "/clear"), LAID_OUT);
    stage
}

#[derive(Default)]
pub(crate) struct Faults {
    pub(crate) daemon: Option<DaemonFailure>,
    pub(crate) open: bool,
    pub(crate) window_info: bool,
    pub(crate) close_sticks: bool,
    pub(crate) click: bool,
    pub(crate) click_refused_from: Option<usize>,
    pub(crate) read_after_click: bool,
    pub(crate) no_listener: bool,
}

pub(crate) enum DaemonFailure {
    Absent,
    Unsupported,
}

pub(crate) struct Emission {
    pub(crate) sender: &'static str,
    pub(crate) id: u32,
}

fn wire(path: &str) -> String {
    path.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '/' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// The rig's shell with a message list that reads absent until it is opened,
/// as GNOME Shell's does.
pub(crate) fn closed_until_opened(world: &Rig) -> Shell<'_> {
    let Shell {
        daemon,
        read,
        listen,
        showing,
        open,
        close,
        click,
    } = world.shell();
    Shell {
        read: Box::new(move |deadline| {
            if world.showing.get() {
                read(deadline)
            } else {
                Err(
                    AdapterError::new(ErrorCode::ActionNotSupported, "no structural identity")
                        .with_details(serde_json::json!({ "kind": "shell_container_unproven" })),
                )
            }
        }),
        daemon,
        listen,
        showing,
        open,
        close,
        click,
    }
}
