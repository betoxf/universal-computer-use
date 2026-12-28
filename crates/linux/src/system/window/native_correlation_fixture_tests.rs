use agent_desktop_core::{WindowInfo, WindowState};

use crate::system::registry::listed_window::ListedWindow;
use crate::system::x11::{ClientList, FrameFacts, X11Client};
use crate::tree::Extents;
use crate::tree::test_support::helpers::x11_client;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shape {
    Shown,
    Iconified,
    Unshown,
    Unread,
}

pub(crate) fn frame(pid: u32, title: &str, shape: Shape, active: bool) -> ListedWindow {
    let (visible, minimized) = match shape {
        Shape::Shown => (Some(true), Some(false)),
        Shape::Iconified => (Some(false), Some(true)),
        Shape::Unshown => (Some(false), Some(false)),
        Shape::Unread => (None, None),
    };
    ListedWindow {
        alert: false,
        app: 0,
        info: WindowInfo {
            id: format!("w-{pid}-{title}-{shape:?}-{active}"),
            title: title.to_owned(),
            app: "app".to_owned(),
            pid: pid.into(),
            process_instance: None,
            bounds: None,
            state: WindowState {
                is_focused: false,
                accessible: true,
                minimized,
                visible,
            },
        },
        active: active && shape != Shape::Unread,
        modal: false,
        dialog: false,
        frame: FrameFacts {
            size_identity: false,
            pid,
            title: title.to_owned(),
            extents: None,
            global_position: false,
        },
        sheet: false,
        unshown: shape == Shape::Unshown,
    }
}

pub(crate) fn global(mut window: ListedWindow, extents: Extents) -> ListedWindow {
    window.frame.global_position = true;
    window.frame.extents = Some(extents);
    window
}

pub(crate) fn client(id: u32, pid: u32, title: &str) -> X11Client {
    X11Client {
        pid: Some(pid),
        title: title.into(),
        ..x11_client(id)
    }
}

pub(crate) fn list(active: Option<u32>, clients: Vec<X11Client>) -> ClientList {
    ClientList { active, clients }
}
