//! A scripted EIS connection for the driver tests. It answers the portal
//! restore, reports both devices resumed, records each input it is given with
//! the held record the driver wrote before it, and can lose the reply to one.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use agent_desktop_core::{AdapterError, Deadline};

use super::edge_send::Route;
use super::eis::{Area, CAP_ALL, Emit, KEYBOARD, LinkEvent, POINTER, StartAnswer, resolve};
use super::eis_session::{EisConnection, EisSession, Reply, Request};
use super::eis_sink::EisSink;
use super::eis_transport::Budget;
use super::virtual_keymap::KEYMAP_TEXT;
use crate::input::held_scope::HeldScope;
use crate::system::test_support::scratch_dir::ScratchDir;

pub(crate) const TOKEN: &str = "tok_1";

fn regions() -> Vec<Area> {
    [("DP-1", 0, 1920, 1080), ("DP-2", 1920, 1280, 800)]
        .map(|(output, x, width, height)| Area {
            x,
            y: 0,
            width,
            height,
            mapping: Some(output.to_owned()),
        })
        .to_vec()
}

#[derive(Default)]
pub(crate) struct Script {
    log: Mutex<Vec<String>>,
    journal: Mutex<Vec<(String, String)>>,
    lose: Mutex<Option<String>>,
    close_fails: std::sync::atomic::AtomicBool,
    sync_count: std::sync::atomic::AtomicUsize,
    synced_before_close: std::sync::atomic::AtomicBool,
    areas: Mutex<Option<Vec<Area>>>,
    start: Mutex<Option<StartAnswer>>,
    pending_at_start: std::sync::atomic::AtomicBool,
    keymap: Mutex<Option<Option<String>>>,
    dir: PathBuf,
}

impl Script {
    pub(crate) fn in_dir(dir: &Path) -> Arc<Self> {
        Arc::new(Self {
            dir: dir.to_path_buf(),
            ..Self::default()
        })
    }

    pub(crate) fn with_regions(&self, areas: Vec<Area>) {
        *self.areas.lock().expect("areas") = Some(areas);
    }

    pub(crate) fn regions(&self) -> Vec<Area> {
        self.areas
            .lock()
            .expect("areas")
            .clone()
            .unwrap_or_else(regions)
    }

    pub(crate) fn pending_seen_at_start(&self) -> bool {
        self.pending_at_start
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(crate) fn answering(&self, answer: StartAnswer) {
        *self.start.lock().expect("start") = Some(answer);
    }

    pub(crate) fn with_keymap(&self, text: Option<String>) {
        *self.keymap.lock().expect("keymap") = Some(text);
    }

    pub(crate) fn keymap(&self) -> Option<String> {
        self.keymap
            .lock()
            .expect("keymap")
            .clone()
            .unwrap_or_else(|| Some(KEYMAP_TEXT.to_owned()))
    }

    pub(crate) fn fail_close(&self) {
        self.close_fails
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub(crate) fn lose_reply_on(&self, label: &str) {
        *self.lose.lock().expect("lose") = Some(label.to_owned());
    }

    pub(crate) fn directory(&self) -> &Path {
        &self.dir
    }

    pub(crate) fn synced_before_close(&self) -> bool {
        self.synced_before_close
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(crate) fn calls(&self) -> Vec<String> {
        self.log.lock().expect("log").clone()
    }

    pub(crate) fn journal_when(&self, label: &str) -> Option<String> {
        let seen = self.journal.lock().expect("journal");
        seen.iter()
            .find(|(at, _)| at == label)
            .map(|(_, text)| text.clone())
    }

    fn note(&self, label: String) {
        let text = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
            .collect::<String>();
        self.journal
            .lock()
            .expect("journal")
            .push((label.clone(), text));
        self.log.lock().expect("log").push(label);
    }
}

fn label_of(input: &Emit) -> String {
    let state = |down: bool| if down { "down" } else { "up" };
    match input {
        Emit::Key { code, down } => format!("key:{code}:{}", state(*down)),
        Emit::Button { code, down } => format!("button:{code}:{}", state(*down)),
        Emit::Motion { dx, dy } => format!("motion:{dx}:{dy}"),
        Emit::Absolute { .. } => "absolute".to_owned(),
        Emit::Await { .. } => "await".to_owned(),
        Emit::Scroll { dx, dy } => format!("scroll:{dx}:{dy}"),
    }
}

pub(crate) struct ScriptedWire {
    script: Arc<Script>,
    resumed: bool,
}

impl ScriptedWire {
    pub(crate) fn of(script: &Arc<Script>) -> Self {
        Self {
            script: Arc::clone(script),
            resumed: false,
        }
    }
}

impl EisConnection for ScriptedWire {
    fn perform(&mut self, request: &Request, _budget: &Budget) -> Reply {
        match request {
            Request::Lookup(_) => Reply::Looked(true),
            Request::Create => Reply::Created,
            Request::Select(_) => Reply::Selected,
            Request::Start { .. } => {
                let pending = crate::system::permissions::consent_record::pending_alive(
                    &self.script.dir,
                    crate::system::permissions::consent_record::now_ms(),
                );
                self.script
                    .pending_at_start
                    .store(pending, std::sync::atomic::Ordering::SeqCst);
                let answer = self.script.start.lock().expect("start").clone();
                Reply::Started(answer.unwrap_or(StartAnswer::Granted {
                    devices: KEYBOARD | POINTER,
                    restore_token: None,
                }))
            }
            Request::Connect => Reply::Connected,
            Request::Poll { .. } => {
                let first = !std::mem::replace(&mut self.resumed, true);
                Reply::Events(if first {
                    vec![LinkEvent::Resumed(CAP_ALL)]
                } else {
                    Vec::new()
                })
            }
            Request::Emit(Emit::Await { .. }) => Reply::Emitted,
            Request::Emit(Emit::Absolute { output, sole, x, y }) => {
                let known = if self.resumed {
                    self.script.regions()
                } else {
                    Vec::new()
                };
                match resolve(&known, output, *sole, *x, *y) {
                    Err(error) => Reply::Fault(error),
                    Ok((x, y)) => {
                        self.script.note(format!("absolute:{x}:{y}"));
                        Reply::Emitted
                    }
                }
            }
            Request::Emit(input) => {
                let label = label_of(input);
                self.script.note(label.clone());
                let lost = self.script.lose.lock().expect("lose").as_deref() == Some(&label);
                if lost {
                    Reply::LinkFault("the connection ended".to_owned())
                } else {
                    Reply::Emitted
                }
            }
            Request::Close => match self.close() {
                Ok(()) => Reply::Closed,
                Err(error) => Reply::NotClosed(error),
            },
            Request::Finish(_) => Reply::Closed,
        }
    }

    fn sync(&mut self, _deadline: Deadline) -> Result<Vec<LinkEvent>, AdapterError> {
        self.script
            .sync_count
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(Vec::new())
    }

    fn close(&mut self) -> Result<(), AdapterError> {
        if self
            .script
            .sync_count
            .load(std::sync::atomic::Ordering::SeqCst)
            > 0
        {
            self.script
                .synced_before_close
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
        self.script.note("Close".to_owned());
        if self
            .script
            .close_fails
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(AdapterError::new(
                agent_desktop_core::ErrorCode::ActionFailed,
                "The portal did not answer Close",
            ));
        }
        Ok(())
    }

    fn keymap(&self) -> Option<String> {
        self.script.keymap()
    }

    fn scope(&self) -> Result<HeldScope, AdapterError> {
        Ok(HeldScope {
            transport: "portal-eis".to_owned(),
            endpoint: "scripted".to_owned(),
            peer: "scripted-peer".to_owned(),
            seat: "eis".to_owned(),
        })
    }
}

thread_local! {
    static NEXT: RefCell<Option<ScriptedWire>> = const { RefCell::new(None) };
    static ROOT: RefCell<Option<ScratchDir>> = const { RefCell::new(None) };
}

fn connect(deadline: Deadline) -> Result<EisSink<ScriptedWire>, AdapterError> {
    let wire = NEXT
        .with(|next| next.borrow_mut().take())
        .ok_or_else(|| AdapterError::internal("no scripted connection"))?;
    EisSession::restore(wire, Some(TOKEN), deadline).map(|(session, _)| EisSink::over(session))
}

fn root() -> Option<PathBuf> {
    ROOT.with(|root| root.borrow().as_ref().map(|dir| dir.to_path_buf()))
}

/// The endpoint of this test's thread, backed by a fresh script and a journal
/// directory of its own.
pub(crate) fn serve(name: &str, bootstrap: bool) -> (Route<EisSink<ScriptedWire>>, Arc<Script>) {
    let dir = ScratchDir::new(&format!("ad-eis-{name}"));
    let script = Script::in_dir(&dir);
    let wire = ScriptedWire {
        script: Arc::clone(&script),
        resumed: false,
    };
    NEXT.with(|next| *next.borrow_mut() = Some(wire));
    ROOT.with(|slot| *slot.borrow_mut() = Some(dir));
    let route = Route {
        connect,
        keeper: None,
        bootstrap,
        root,
    };
    (route, script)
}
