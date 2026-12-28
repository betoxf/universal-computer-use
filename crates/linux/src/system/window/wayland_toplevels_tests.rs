use std::os::unix::net::UnixStream;

use agent_desktop_core::Deadline;

use super::*;
use crate::system::display::wayland_registry::open_stream;
use crate::system::test_support::wayland_wire::{
    Binding, bindings, callback_done, event, first_round, read_until_sync, send, spawn_compositor,
    string_arg, sync_callback,
};

const MANAGER_NAME: u32 = 7;
const LIST_NAME: u32 = 8;
const FIRST_SERVER_ID: u32 = 0xff00_0000;

enum Family {
    Wlr,
    Ext,
}

struct Scripted<'a> {
    title: &'a str,
    app_id: &'a str,
    activated: bool,
    closed: bool,
}

fn deadline() -> Deadline {
    Deadline::after(5_000).expect("a deadline builds")
}

fn array_arg(bytes: &[u8]) -> Vec<u8> {
    let mut out = u32::try_from(bytes.len())
        .expect("a short array")
        .to_le_bytes()
        .to_vec();
    out.extend_from_slice(bytes);
    while out.len() % 4 != 0 {
        out.push(0);
    }
    out
}

fn new_id(id: u32) -> Vec<u8> {
    id.to_le_bytes().to_vec()
}

fn handle_events(family: &Family, id: u32, handle: &Scripted<'_>) -> Vec<u8> {
    let mut out = Vec::new();
    match family {
        Family::Wlr => {
            out.extend(event(id, 0, &string_arg(handle.title)));
            out.extend(event(id, 1, &string_arg(handle.app_id)));
            let state: Vec<u8> = if handle.activated {
                2u32.to_ne_bytes().to_vec()
            } else {
                Vec::new()
            };
            out.extend(event(id, 4, &array_arg(&state)));
            out.extend(event(id, 5, &[]));
            if handle.closed {
                out.extend(event(id, 6, &[]));
            }
        }
        Family::Ext => {
            out.extend(event(id, 2, &string_arg(handle.title)));
            out.extend(event(id, 3, &string_arg(handle.app_id)));
            out.extend(event(id, 4, &string_arg("opaque")));
            out.extend(event(id, 1, &[]));
            if handle.closed {
                out.extend(event(id, 0, &[]));
            }
        }
    }
    out
}

fn read_scripted(
    advertised: &'static [(u32, &'static str, u32)],
    family: Family,
    handles: Vec<Scripted<'static>>,
) -> Option<Vec<ToplevelHint>> {
    let (client, compositor) = UnixStream::pair().expect("a socket pair");
    let thread = spawn_compositor(compositor, move |stream| {
        first_round(stream, advertised);
        if !advertised
            .iter()
            .any(|global| global.1.contains("foreign_toplevel"))
        {
            return;
        }
        let requests = read_until_sync(stream);
        let bound: Vec<Binding> = bindings(&requests);
        if let Some(manager) = bound.first() {
            let mut reply = Vec::new();
            for (index, handle) in handles.iter().enumerate() {
                let id = FIRST_SERVER_ID + u32::try_from(index).expect("few handles");
                reply.extend(event(manager.id, 0, &new_id(id)));
                reply.extend(handle_events(&family, id, handle));
            }
            reply.extend(callback_done(sync_callback(&requests)));
            send(stream, &reply);
        }
    });
    let link = open_stream::<State>(client).expect("a stream opens");
    let listed = read_handles(link, deadline()).expect("the compositor answers");
    thread.join().expect("the compositor thread ends");
    listed
}

fn plain(title: &'static str, app_id: &'static str) -> Scripted<'static> {
    Scripted {
        title,
        app_id,
        activated: false,
        closed: false,
    }
}

const WLR_ONLY: &[(u32, &str, u32)] = &[(MANAGER_NAME, "zwlr_foreign_toplevel_manager_v1", 3)];
const EXT_ONLY: &[(u32, &str, u32)] = &[(LIST_NAME, "ext_foreign_toplevel_list_v1", 1)];
const NEITHER: &[(u32, &str, u32)] = &[(4, "wl_seat", 9)];

#[test]
fn a_manager_lists_title_app_id_and_the_activated_state_of_each_handle() {
    let listed = read_scripted(
        WLR_ONLY,
        Family::Wlr,
        vec![
            plain("One", "org.one"),
            Scripted {
                activated: true,
                ..plain("Two", "org.two")
            },
        ],
    )
    .expect("a list");
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].title.as_deref(), Some("One"));
    assert_eq!(listed[0].app_id.as_deref(), Some("org.one"));
    assert!(!listed[0].activated);
    assert!(listed[1].activated);
}

#[test]
fn a_session_with_only_the_list_protocol_still_lists_its_handles() {
    let listed = read_scripted(
        EXT_ONLY,
        Family::Ext,
        vec![plain("Solo", "org.solo"), plain("Solo", "org.solo")],
    )
    .expect("a list");
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[1].title.as_deref(), Some("Solo"));
    assert_eq!(listed[1].app_id.as_deref(), Some("org.solo"));
}

#[test]
fn a_handle_that_closed_inside_the_read_is_dropped() {
    let listed = read_scripted(
        WLR_ONLY,
        Family::Wlr,
        vec![
            plain("Stays", "org.stays"),
            Scripted {
                closed: true,
                ..plain("Goes", "org.goes")
            },
        ],
    )
    .expect("a list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].title.as_deref(), Some("Stays"));
}

#[test]
fn an_advertised_manager_with_no_toplevel_is_an_empty_list() {
    assert_eq!(
        read_scripted(WLR_ONLY, Family::Wlr, Vec::new()),
        Some(Vec::new())
    );
}

#[test]
fn a_compositor_that_advertises_neither_protocol_is_no_answer() {
    assert_eq!(read_scripted(NEITHER, Family::Wlr, Vec::new()), None);
}

#[test]
#[ignore = "needs a live compositor socket in U23_WAYLAND_SOCKET and frame names in U23_FRAMES; run in the wl lab"]
fn a_live_compositor_list_classifies_each_frame_name() {
    use crate::system::window::toplevel_hint::classify;

    let socket = std::env::var("U23_WAYLAND_SOCKET").expect("a socket path");
    let frames = std::env::var("U23_FRAMES").expect("frame names");
    let listed = read_path(std::path::Path::new(&socket), deadline())
        .expect("the compositor answers")
        .expect("a toplevel protocol is advertised");
    for handle in &listed {
        println!("handle title={:?} app_id={:?}", handle.title, handle.app_id);
    }
    for frame in frames.lines() {
        println!("frame {frame:?} -> {:?}", classify(frame, None, &listed));
    }
}
