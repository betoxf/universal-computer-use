//! A scripted Mutter RemoteDesktop and ScreenCast service on a private session
//! bus. It logs every call the sink makes, snapshots the held-input journal at
//! each call, and can delay a reply, answer a call with a scripted error, or
//! answer a key up with the error Mutter gives for a key no session pressed
//! (P6-22).

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use zbus::connection::Builder;
use zbus::zvariant::OwnedObjectPath;
use zbus::{Connection, fdo};

const SESSIONS: u32 = 6;

/// How the scripted service answers a call it was told to break.
#[derive(Clone, Copy)]
pub(super) enum Answer {
    Late(Duration),
    AccessDenied,
    UnknownObject,
}

struct Rule {
    label: String,
    answer: Answer,
    once: bool,
}

#[derive(Default)]
pub(super) struct Script {
    calls: Mutex<Vec<String>>,
    journal_at: Mutex<Vec<(String, String)>>,
    rules: Mutex<Vec<Rule>>,
    pressed: Mutex<HashSet<u32>>,
    journal_dir: Mutex<Option<PathBuf>>,
    created: AtomicU32,
}

impl Script {
    pub(super) fn watching(journal_dir: PathBuf) -> Arc<Self> {
        let script = Arc::new(Self::default());
        *script.journal_dir.lock().expect("script") = Some(journal_dir);
        script
    }

    pub(super) fn lose_reply_on(&self, label: &str) {
        self.answer(label, Answer::Late(Duration::from_secs(30)), false);
    }

    pub(super) fn answer(&self, label: &str, answer: Answer, once: bool) {
        self.rules.lock().expect("script").push(Rule {
            label: label.to_owned(),
            answer,
            once,
        });
    }

    pub(super) fn holding(&self, keysym: u32) {
        self.pressed.lock().expect("script").insert(keysym);
    }

    pub(super) fn calls(&self) -> Vec<String> {
        self.calls.lock().expect("script").clone()
    }

    pub(super) fn journal_when(&self, label: &str) -> Option<String> {
        self.journal_at
            .lock()
            .expect("script")
            .iter()
            .find(|(at, _)| at == label)
            .map(|(_, journal)| journal.clone())
    }

    fn journal_now(&self) -> String {
        let dir = self.journal_dir.lock().expect("script").clone();
        let Some(listing) = dir.and_then(|dir| std::fs::read_dir(dir).ok()) else {
            return String::new();
        };
        listing
            .flatten()
            .filter(|file| file.path().extension().is_some_and(|ext| ext == "json"))
            .filter_map(|file| std::fs::read_to_string(file.path()).ok())
            .collect()
    }

    async fn arrive(&self, label: String) -> fdo::Result<()> {
        let journal = self.journal_now();
        self.journal_at
            .lock()
            .expect("script")
            .push((label.clone(), journal));
        self.calls.lock().expect("script").push(label.clone());
        let answer = {
            let mut rules = self.rules.lock().expect("script");
            let at = rules.iter().position(|rule| rule.label == label);
            at.map(|at| {
                if rules[at].once {
                    rules.remove(at).answer
                } else {
                    rules[at].answer
                }
            })
        };
        match answer {
            None => Ok(()),
            Some(Answer::Late(delay)) => {
                async_io::Timer::after(delay).await;
                Ok(())
            }
            Some(Answer::AccessDenied) => Err(fdo::Error::AccessDenied("scripted".into())),
            Some(Answer::UnknownObject) => Err(fdo::Error::UnknownObject("scripted".into())),
        }
    }
}

struct Desktop(Arc<Script>);

#[zbus::interface(name = "org.gnome.Mutter.RemoteDesktop")]
impl Desktop {
    #[zbus(property)]
    fn version(&self) -> i32 {
        2
    }

    async fn create_session(&self) -> OwnedObjectPath {
        let _ = self.0.arrive("CreateSession".into()).await;
        let number = self.0.created.fetch_add(1, Ordering::SeqCst) + 1;
        OwnedObjectPath::try_from(format!("/org/gnome/Mutter/RemoteDesktop/Session/u{number}"))
            .expect("a valid path")
    }
}

struct Session(Arc<Script>);

#[zbus::interface(name = "org.gnome.Mutter.RemoteDesktop.Session")]
impl Session {
    #[zbus(property)]
    fn session_id(&self) -> String {
        "scripted-session".to_owned()
    }

    async fn start(&self) -> fdo::Result<()> {
        self.0.arrive("Start".into()).await
    }

    async fn stop(&self) -> fdo::Result<()> {
        self.0.arrive("Stop".into()).await
    }

    async fn notify_keyboard_keysym(&self, keysym: u32, down: bool) -> fdo::Result<()> {
        let edge = if down { "down" } else { "up" };
        let known = {
            let mut pressed = self.0.pressed.lock().expect("script");
            if down {
                pressed.insert(keysym);
                true
            } else {
                pressed.remove(&keysym)
            }
        };
        self.0.arrive(format!("key:{keysym:x}:{edge}")).await?;
        if known {
            Ok(())
        } else {
            Err(fdo::Error::Failed("Invalid key event (0)".to_owned()))
        }
    }

    async fn notify_pointer_button(&self, button: i32, down: bool) -> fdo::Result<()> {
        let edge = if down { "down" } else { "up" };
        self.0.arrive(format!("button:{button}:{edge}")).await
    }

    async fn notify_pointer_motion_absolute(
        &self,
        stream: &str,
        x: f64,
        y: f64,
    ) -> fdo::Result<()> {
        self.0.arrive(format!("absolute:{stream}:{x}:{y}")).await
    }

    async fn notify_pointer_motion_relative(&self, dx: f64, dy: f64) -> fdo::Result<()> {
        self.0.arrive(format!("relative:{dx}:{dy}")).await
    }
}

struct ScreenCast(Arc<Script>);

#[zbus::interface(name = "org.gnome.Mutter.ScreenCast")]
impl ScreenCast {
    async fn create_session(
        &self,
        _options: std::collections::HashMap<String, zbus::zvariant::Value<'_>>,
    ) -> OwnedObjectPath {
        let _ = self.0.arrive("ScreenCast.CreateSession".into()).await;
        OwnedObjectPath::try_from("/org/gnome/Mutter/ScreenCast/Session/u1").expect("a valid path")
    }
}

struct CastSession(Arc<Script>);

#[zbus::interface(name = "org.gnome.Mutter.ScreenCast.Session")]
impl CastSession {
    async fn record_monitor(
        &self,
        connector: &str,
        _options: std::collections::HashMap<String, zbus::zvariant::Value<'_>>,
    ) -> OwnedObjectPath {
        let _ = self.0.arrive(format!("RecordMonitor:{connector}")).await;
        OwnedObjectPath::try_from("/org/gnome/Mutter/ScreenCast/Stream/u1").expect("a valid path")
    }
}

pub(super) fn serve(address: &str, script: &Arc<Script>) -> Connection {
    let mut builder = Builder::address(address)
        .expect("the session address parses")
        .name("org.gnome.Mutter.RemoteDesktop")
        .expect("the service name is valid")
        .name("org.gnome.Mutter.ScreenCast")
        .expect("the service name is valid")
        .serve_at(
            "/org/gnome/Mutter/RemoteDesktop",
            Desktop(Arc::clone(script)),
        )
        .expect("the desktop registers")
        .serve_at(
            "/org/gnome/Mutter/ScreenCast",
            ScreenCast(Arc::clone(script)),
        )
        .expect("the screen cast registers")
        .serve_at(
            "/org/gnome/Mutter/ScreenCast/Session/u1",
            CastSession(Arc::clone(script)),
        )
        .expect("the cast session registers");
    for number in 1..=SESSIONS {
        builder = builder
            .serve_at(
                format!("/org/gnome/Mutter/RemoteDesktop/Session/u{number}"),
                Session(Arc::clone(script)),
            )
            .expect("the session registers");
    }
    zbus::block_on(builder.build()).expect("the scripted compositor serves the bus")
}

use crate::tree::test_support::atspi_seam::{Scene, drive as seam_drive, in_child};

pub(super) fn run(
    test: &str,
    configure: impl FnOnce(&Script),
    check: impl FnOnce(&Scene),
    judge: impl FnOnce(&Script),
) {
    let served: Arc<Mutex<Option<Arc<Script>>>> = Arc::default();
    let slot = Arc::clone(&served);
    seam_drive(
        test,
        &[],
        move |seam| {
            let script = Script::watching(seam.runtime_dir().join("agent-desktop-input"));
            configure(&script);
            let peer = serve(seam.session_address(), &script);
            *slot.lock().expect("slot") = Some(script);
            let (listener, display) = seam.serve_display();
            ((peer, listener), vec![display])
        },
        check,
    );
    if in_child() {
        return;
    }
    let script = served.lock().expect("slot").clone().expect("served");
    judge(&script);
}
