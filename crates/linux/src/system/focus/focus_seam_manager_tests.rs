use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    AtomEnum, ChangeWindowAttributesAux, ConnectionExt, CreateWindowAux, EventMask, PropMode,
    WindowClass,
};
use x11rb::wrapper::ConnectionExt as WrapperExt;

use super::seam_world::TITLE;
use crate::system::x11::seam::Seam;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::system::focus) enum Step {
    Grant,
    Ignore,
    Dialog,
    Twin,
    GrantTwin,
    TwinOnDesktop,
}

pub(in crate::system::focus) struct Manager {
    pub(in crate::system::focus) log: Arc<Mutex<Vec<String>>>,
    pub(in crate::system::focus) stop: Arc<AtomicBool>,
    pub(in crate::system::focus) handle: Option<JoinHandle<()>>,
}

pub(in crate::system::focus) fn publish(
    connection: &impl Connection,
    root: u32,
    windows: &[u32],
    names: &Names,
) {
    for atom in [names.list, names.stacking] {
        connection
            .change_property32(PropMode::REPLACE, root, atom, AtomEnum::WINDOW, windows)
            .expect("list");
    }
    connection.flush().expect("flushed");
}

#[derive(Clone, Copy)]
pub(in crate::system::focus) struct Names {
    pub(in crate::system::focus) list: u32,
    pub(in crate::system::focus) stacking: u32,
    pub(in crate::system::focus) active: u32,
    pub(in crate::system::focus) current: u32,
    pub(in crate::system::focus) state: u32,
    pub(in crate::system::focus) pid: u32,
    pub(in crate::system::focus) title: u32,
    pub(in crate::system::focus) utf8: u32,
}

pub(in crate::system::focus) fn names_of(seam: &Seam) -> Names {
    Names {
        list: seam.atom("_NET_CLIENT_LIST"),
        stacking: seam.atom("_NET_CLIENT_LIST_STACKING"),
        active: seam.atom("_NET_ACTIVE_WINDOW"),
        current: seam.atom("_NET_CURRENT_DESKTOP"),
        state: seam.atom("_NET_WM_STATE"),
        pid: seam.atom("_NET_WM_PID"),
        title: seam.atom("_NET_WM_NAME"),
        utf8: seam.atom("UTF8_STRING"),
    }
}

pub(in crate::system::focus) fn create_client(
    connection: &impl Connection,
    root: u32,
    names: &Names,
    title: &str,
    transient_for: Option<u32>,
) -> u32 {
    let window = connection.generate_id().expect("id");
    connection
        .create_window(
            0,
            window,
            root,
            0,
            0,
            200,
            150,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new().background_pixel(0x00_20_40_60),
        )
        .expect("created");
    connection
        .change_property32(
            PropMode::REPLACE,
            window,
            names.pid,
            AtomEnum::CARDINAL,
            &[std::process::id()],
        )
        .expect("pid");
    connection
        .change_property8(
            PropMode::REPLACE,
            window,
            names.title,
            names.utf8,
            title.as_bytes(),
        )
        .expect("title");
    if let Some(parent) = transient_for {
        connection
            .change_property32(
                PropMode::REPLACE,
                window,
                AtomEnum::WM_TRANSIENT_FOR,
                AtomEnum::WINDOW,
                &[parent],
            )
            .expect("transient");
    }
    connection.map_window(window).expect("mapped");
    connection.flush().expect("flushed");
    window
}

pub(in crate::system::focus) fn start_manager(
    display: String,
    names: Names,
    client: u32,
    mut windows: Vec<u32>,
    mut steps: Vec<Step>,
) -> Manager {
    let log = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let ready = Arc::new(AtomicBool::new(false));
    let handle = {
        let (log, stop, ready) = (Arc::clone(&log), Arc::clone(&stop), Arc::clone(&ready));
        std::thread::spawn(move || {
            let (connection, screen) = crate::system::x11::connect(&display).expect("a manager");
            let root = connection.setup().roots[screen].root;
            connection
                .change_window_attributes(
                    root,
                    &ChangeWindowAttributesAux::new().event_mask(
                        EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                    ),
                )
                .expect("sent")
                .check()
                .expect("the manager owns the root redirect");
            ready.store(true, Ordering::SeqCst);
            while !stop.load(Ordering::SeqCst) {
                let Ok(Some(event)) = connection.poll_for_event() else {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                };
                match event {
                    Event::MapRequest(request) => {
                        let _ = connection.map_window(request.window);
                    }
                    Event::ClientMessage(message) if message.type_ == names.active => {
                        log.lock().expect("log").push("activate".to_owned());
                        let step = if steps.is_empty() {
                            Step::Ignore
                        } else {
                            steps.remove(0)
                        };
                        match step {
                            Step::Grant | Step::GrantTwin => {
                                if step == Step::GrantTwin {
                                    let twin =
                                        create_client(&connection, root, &names, TITLE, None);
                                    windows.push(twin);
                                    publish(&connection, root, &windows, &names);
                                }
                                let _ = connection.delete_property(message.window, names.state);
                                let _ = connection.change_property32(
                                    PropMode::REPLACE,
                                    root,
                                    names.active,
                                    AtomEnum::WINDOW,
                                    &[message.window],
                                );
                            }
                            Step::Dialog => {
                                let dialog = create_client(
                                    &connection,
                                    root,
                                    &names,
                                    "Save changes?",
                                    Some(client),
                                );
                                windows.push(dialog);
                                publish(&connection, root, &windows, &names);
                                let _ = connection.change_property32(
                                    PropMode::REPLACE,
                                    root,
                                    names.active,
                                    AtomEnum::WINDOW,
                                    &[dialog],
                                );
                            }
                            Step::Twin => {
                                let twin = create_client(&connection, root, &names, TITLE, None);
                                windows.push(twin);
                                publish(&connection, root, &windows, &names);
                            }
                            Step::Ignore | Step::TwinOnDesktop => {}
                        }
                        let _ = connection.flush();
                    }
                    Event::ClientMessage(message) if message.type_ == names.current => {
                        let desktop = message.data.as_data32()[0];
                        log.lock().expect("log").push(format!("desktop {desktop}"));
                        let _ = connection.change_property32(
                            PropMode::REPLACE,
                            root,
                            names.current,
                            AtomEnum::CARDINAL,
                            &[desktop],
                        );
                        if steps.first() == Some(&Step::TwinOnDesktop) {
                            steps.remove(0);
                            let twin = create_client(&connection, root, &names, TITLE, None);
                            windows.push(twin);
                            publish(&connection, root, &windows, &names);
                        }
                        let _ = connection.flush();
                    }
                    _ => {}
                }
            }
        })
    };
    while !ready.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(2));
    }
    Manager {
        log,
        stop,
        handle: Some(handle),
    }
}
