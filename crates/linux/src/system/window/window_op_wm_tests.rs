use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{AtomEnum, ConfigureWindowAux, ConnectionExt, EventMask, PropMode};
use x11rb::wrapper::ConnectionExt as WrapperExt;

use crate::system::x11::control::control_send::WindowWrite;
use crate::system::x11::control::window_facts::WindowFacts;
use crate::system::x11::seam::Seam;
use crate::tree::Extents;

pub(super) type Reaction = fn(&[WindowWrite]) -> WindowFacts;

#[derive(Clone, Copy)]
pub(super) enum Mode {
    Obey,
    Ignore,
    React(Reaction),
    Late(u64),
    Steps(Steps),
}

pub(super) type Steps = fn(&[WindowWrite]) -> Vec<(u64, WindowFacts)>;

pub(super) fn facts(x: i32, y: i32, width: i32, height: i32) -> WindowFacts {
    WindowFacts {
        client: Extents {
            x,
            y,
            width,
            height,
        },
        hidden: false,
        maximized_vertical: false,
        maximized_horizontal: false,
        allowed: Default::default(),
    }
}

fn obeyed(mut current: WindowFacts, write: &WindowWrite) -> WindowFacts {
    match write {
        WindowWrite::MoveResize {
            x,
            y,
            width,
            height,
        } => {
            current.client.x = x.unwrap_or(current.client.x);
            current.client.y = y.unwrap_or(current.client.y);
            current.client.width = width.map_or(current.client.width, |value| value as i32);
            current.client.height = height.map_or(current.client.height, |value| value as i32);
        }
        WindowWrite::Iconify => current.hidden = true,
        WindowWrite::SetMaximized(on) => {
            current.maximized_vertical = *on;
            current.maximized_horizontal = *on;
        }
    }
    current
}

pub(super) struct Atoms {
    pub(super) state: u32,
    pub(super) hidden: u32,
    pub(super) vertical: u32,
    pub(super) horizontal: u32,
    moveresize: u32,
    change_state: u32,
    activate: u32,
}

pub(super) fn decode(
    event: &x11rb::protocol::xproto::ClientMessageEvent,
    atoms: &Atoms,
) -> Option<WindowWrite> {
    let data = event.data.as_data32();
    if event.type_ == atoms.moveresize {
        let flag = |bit: u32| data[0] & (1 << bit) != 0;
        return Some(WindowWrite::MoveResize {
            x: flag(8).then_some(data[1] as i32),
            y: flag(9).then_some(data[2] as i32),
            width: flag(10).then_some(data[3]),
            height: flag(11).then_some(data[4]),
        });
    }
    if event.type_ == atoms.change_state {
        return Some(WindowWrite::Iconify);
    }
    (event.type_ == atoms.state)
        .then(|| WindowWrite::SetMaximized(data[0] == 1 && data[1] == atoms.vertical))
}

pub(super) fn publish(
    connection: &x11rb::rust_connection::RustConnection,
    window: u32,
    atoms: &Atoms,
    facts: &WindowFacts,
) {
    let mut listed = Vec::new();
    if facts.hidden {
        listed.push(atoms.hidden);
    }
    if facts.maximized_vertical {
        listed.push(atoms.vertical);
    }
    if facts.maximized_horizontal {
        listed.push(atoms.horizontal);
    }
    let _ = connection.change_property32(
        PropMode::REPLACE,
        window,
        atoms.state,
        AtomEnum::ATOM,
        &listed,
    );
    let _ = connection.configure_window(
        window,
        &ConfigureWindowAux::new()
            .x(facts.client.x)
            .y(facts.client.y)
            .width(facts.client.width as u32)
            .height(facts.client.height as u32),
    );
    let _ = connection.flush();
}

pub(super) struct Wm {
    stop: Arc<AtomicBool>,
    pub(super) written: Arc<Mutex<Vec<WindowWrite>>>,
    pub(super) targets: Arc<Mutex<Vec<u32>>>,
    join: Option<JoinHandle<()>>,
}

impl Wm {
    pub(super) fn start(display: &str, windows: Vec<u32>, mode: Mode, start: WindowFacts) -> Self {
        let (connection, screen) = crate::system::x11::connect(display).expect("connects");
        let root = connection.setup().roots[screen].root;
        let intern = |name: &str| {
            connection
                .intern_atom(false, name.as_bytes())
                .expect("sent")
                .reply()
                .expect("interned")
                .atom
        };
        let atoms = Atoms {
            state: intern("_NET_WM_STATE"),
            hidden: intern("_NET_WM_STATE_HIDDEN"),
            vertical: intern("_NET_WM_STATE_MAXIMIZED_VERT"),
            horizontal: intern("_NET_WM_STATE_MAXIMIZED_HORZ"),
            moveresize: intern("_NET_MOVERESIZE_WINDOW"),
            change_state: intern("WM_CHANGE_STATE"),
            activate: intern("_NET_ACTIVE_WINDOW"),
        };
        connection
            .change_window_attributes(
                root,
                &x11rb::protocol::xproto::ChangeWindowAttributesAux::new()
                    .event_mask(EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY),
            )
            .expect("sent")
            .check()
            .expect("the manager owns the root redirect");
        let stop = Arc::new(AtomicBool::new(false));
        let written = Arc::new(Mutex::new(Vec::new()));
        let targets = Arc::new(Mutex::new(Vec::new()));
        let (flag, log, hit) = (stop.clone(), written.clone(), targets.clone());
        let join = std::thread::spawn(move || {
            let mut current = start;
            while !flag.load(Ordering::Relaxed) {
                match connection.poll_for_event() {
                    Ok(Some(Event::ClientMessage(event))) => {
                        if event.type_ == atoms.activate
                            && windows.contains(&event.window)
                            && !matches!(mode, Mode::Ignore)
                        {
                            current.hidden = false;
                            publish(&connection, event.window, &atoms, &current);
                            continue;
                        }
                        let Some(write) = decode(&event, &atoms) else {
                            continue;
                        };
                        let mut all = log.lock().expect("log");
                        all.push(write.clone());
                        hit.lock().expect("targets").push(event.window);
                        match mode {
                            Mode::Ignore => continue,
                            Mode::Obey => current = obeyed(current, &write),
                            Mode::Steps(steps) => {
                                let plan = steps(&all);
                                drop(all);
                                for (pause, facts) in plan {
                                    std::thread::sleep(Duration::from_millis(pause));
                                    current = facts;
                                    for window in &windows {
                                        if *window == event.window {
                                            publish(&connection, *window, &atoms, &current);
                                        }
                                    }
                                }
                                continue;
                            }
                            Mode::Late(ms) => {
                                std::thread::sleep(Duration::from_millis(ms));
                                current = obeyed(current, &write);
                            }
                            Mode::React(react) => current = react(&all),
                        }
                        drop(all);
                        for window in &windows {
                            if *window == event.window {
                                publish(&connection, *window, &atoms, &current);
                            }
                        }
                    }
                    Ok(Some(_)) => {}
                    _ => std::thread::sleep(Duration::from_millis(3)),
                }
            }
        });
        Self {
            stop,
            written,
            targets,
            join: Some(join),
        }
    }
}

impl Drop for Wm {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

pub(super) fn atoms_of(seam: &Seam) -> Atoms {
    Atoms {
        state: seam.atom("_NET_WM_STATE"),
        hidden: seam.atom("_NET_WM_STATE_HIDDEN"),
        vertical: seam.atom("_NET_WM_STATE_MAXIMIZED_VERT"),
        horizontal: seam.atom("_NET_WM_STATE_MAXIMIZED_HORZ"),
        moveresize: 0,
        change_state: 0,
        activate: 0,
    }
}
