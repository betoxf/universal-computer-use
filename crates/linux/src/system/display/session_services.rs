//! The session facts that live behind a service: a bus name that has an owner, or a tool on `PATH`.

use std::sync::Mutex;

use agent_desktop_core::Deadline;
use zbus::Connection;

use crate::system::bus::session_bus::SessionBus;
use crate::system::{classify, within};

const MUTTER_REMOTE_DESKTOP: &str = "org.gnome.Mutter.RemoteDesktop";
const BUS_DAEMON: &str = "org.freedesktop.DBus";
const BUS_DAEMON_PATH: &str = "/org/freedesktop/DBus";
const CLIPBOARD_TOOLS: [&str; 2] = ["wl-copy", "wl-paste"];
const VIRTUAL_KEYBOARD_MANAGER: &str = "zwp_virtual_keyboard_manager_v1";
const VIRTUAL_POINTER_MANAGER: &str = "zwlr_virtual_pointer_manager_v1";
const VIRTUAL_POINTER_MIN_VERSION: u32 = 2;
const NATIVE_CAPTURE_MANAGERS: [&str; 2] = [
    "ext_image_copy_capture_manager_v1",
    "zwlr_screencopy_manager_v1",
];
const NATIVE_CLIPBOARD_MANAGERS: [&str; 1] = ["ext_data_control_manager_v1"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ServiceFact {
    Present,
    Absent,
    Unread,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Service {
    RemoteDesktop,
    PortalScreenshot,
    WlClipboardTools,
    NativeCapture,
    NativeClipboard,
    VirtualKeyboard,
    VirtualPointer,
    PortalGrant,
}

impl Service {
    pub(crate) const ALL: [Self; 8] = [
        Self::RemoteDesktop,
        Self::PortalScreenshot,
        Self::WlClipboardTools,
        Self::NativeCapture,
        Self::NativeClipboard,
        Self::VirtualKeyboard,
        Self::VirtualPointer,
        Self::PortalGrant,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Facts {
    pub(crate) remote_desktop: ServiceFact,
    pub(crate) portal_screenshot: ServiceFact,
    pub(crate) wl_clipboard_tools: ServiceFact,
    pub(crate) native_capture: ServiceFact,
    pub(crate) native_clipboard: ServiceFact,
    pub(crate) virtual_keyboard: ServiceFact,
    pub(crate) virtual_pointer: ServiceFact,
    pub(crate) portal_grant: ServiceFact,
}

impl Facts {
    pub(crate) const UNREAD: Self = Self::filled(ServiceFact::Unread);

    pub(crate) const fn filled(fact: ServiceFact) -> Self {
        Self {
            remote_desktop: fact,
            portal_screenshot: fact,
            wl_clipboard_tools: fact,
            native_capture: fact,
            native_clipboard: fact,
            virtual_keyboard: fact,
            virtual_pointer: fact,
            portal_grant: fact,
        }
    }

    fn slot(&mut self, service: Service) -> &mut ServiceFact {
        match service {
            Service::RemoteDesktop => &mut self.remote_desktop,
            Service::PortalScreenshot => &mut self.portal_screenshot,
            Service::WlClipboardTools => &mut self.wl_clipboard_tools,
            Service::NativeCapture => &mut self.native_capture,
            Service::NativeClipboard => &mut self.native_clipboard,
            Service::VirtualKeyboard => &mut self.virtual_keyboard,
            Service::VirtualPointer => &mut self.virtual_pointer,
            Service::PortalGrant => &mut self.portal_grant,
        }
    }
}

/// The facts one epoch has settled. Only `Present` is kept: a service that
/// is absent, or a read that failed or ran out of time, is asked again on the
/// next call, so a service that starts later is seen.
pub(crate) struct ServiceMemo(Mutex<Facts>);

impl ServiceMemo {
    pub(crate) const fn new() -> Self {
        Self(Mutex::new(Facts::UNREAD))
    }

    /// Reads only the wanted services. A service not wanted keeps what the
    /// epoch settled, or stays `Unread`, and is never asked.
    pub(crate) fn read_of(
        &self,
        wanted: &[Service],
        read: &dyn Fn(Service) -> ServiceFact,
    ) -> Facts {
        let mut facts = *self.0.lock().unwrap_or_else(|error| error.into_inner());
        for &service in wanted {
            if *facts.slot(service) == ServiceFact::Unread || service == Service::PortalGrant {
                *facts.slot(service) = read(service);
            }
        }
        let mut kept = self.0.lock().unwrap_or_else(|error| error.into_inner());
        for &service in wanted
            .iter()
            .filter(|service| **service != Service::PortalGrant)
        {
            let fact = *facts.slot(service);
            if *kept.slot(service) == ServiceFact::Unread && fact == ServiceFact::Present {
                *kept.slot(service) = fact;
            }
        }
        facts
    }
}

pub(crate) fn read_live(
    service: Service,
    desktop: &super::session_capabilities::DesktopTransport,
    deadline: Deadline,
) -> ServiceFact {
    match service {
        Service::RemoteDesktop => name_fact(MUTTER_REMOTE_DESKTOP, deadline),
        Service::PortalScreenshot => name_fact(
            crate::system::capture::wayland_portal_call::PORTAL_SERVICE,
            deadline,
        ),
        Service::WlClipboardTools => tools_fact(std::env::var_os("PATH").as_deref()),
        Service::NativeCapture => match desktop {
            super::session_capabilities::DesktopTransport::Wayland(path) => {
                any_global_fact(path, &NATIVE_CAPTURE_MANAGERS, deadline)
            }
            _ => ServiceFact::Absent,
        },
        Service::NativeClipboard => match desktop {
            super::session_capabilities::DesktopTransport::Wayland(path) => {
                any_global_fact(path, &NATIVE_CLIPBOARD_MANAGERS, deadline)
            }
            _ => ServiceFact::Absent,
        },
        Service::PortalGrant => crate::input::wayland::eis_wire::grant_fact(deadline),
        Service::VirtualKeyboard => match desktop {
            super::session_capabilities::DesktopTransport::Wayland(path) => {
                global_fact(path, VIRTUAL_KEYBOARD_MANAGER, 1, deadline)
            }
            _ => ServiceFact::Absent,
        },
        Service::VirtualPointer => match desktop {
            super::session_capabilities::DesktopTransport::Wayland(path) => global_fact(
                path,
                VIRTUAL_POINTER_MANAGER,
                VIRTUAL_POINTER_MIN_VERSION,
                deadline,
            ),
            _ => ServiceFact::Absent,
        },
    }
}

pub(crate) fn tool_fact(tool: &str, search_path: Option<&std::ffi::OsStr>) -> ServiceFact {
    if crate::input::clipboard::wayland::locate(tool, search_path).is_some() {
        ServiceFact::Present
    } else {
        ServiceFact::Absent
    }
}

pub(crate) fn tools_fact(search_path: Option<&std::ffi::OsStr>) -> ServiceFact {
    if CLIPBOARD_TOOLS
        .iter()
        .all(|tool| tool_fact(tool, search_path) == ServiceFact::Present)
    {
        ServiceFact::Present
    } else {
        ServiceFact::Absent
    }
}

/// Whether the compositor on `path` advertises `interface` at or above
/// `min_version`, read from the registry of the session. A compositor that
/// answers nothing usable is unread.
fn global_fact(
    path: &std::path::Path,
    interface: &str,
    min_version: u32,
    deadline: Deadline,
) -> ServiceFact {
    any_global_fact_min(path, &[interface], min_version, deadline)
}

/// Whether the compositor on `path` advertises any of `interfaces`, read from
/// one registry pass. A compositor that answers nothing usable is unread.
fn any_global_fact(path: &std::path::Path, interfaces: &[&str], deadline: Deadline) -> ServiceFact {
    any_global_fact_min(path, interfaces, 1, deadline)
}

fn any_global_fact_min(
    path: &std::path::Path,
    interfaces: &[&str],
    min_version: u32,
    deadline: Deadline,
) -> ServiceFact {
    match super::wayland_registry::SessionGlobals::new(path.to_path_buf()).read(deadline) {
        Ok(Some(record)) if record.is_valid() => {
            if interfaces.iter().any(|interface| {
                record
                    .version_of(interface)
                    .is_some_and(|version| version >= min_version)
            }) {
                ServiceFact::Present
            } else {
                ServiceFact::Absent
            }
        }
        _ => ServiceFact::Unread,
    }
}

fn name_fact(name: &str, deadline: Deadline) -> ServiceFact {
    let Ok(connection) = SessionBus::get(deadline) else {
        return ServiceFact::Unread;
    };
    fact_from(has_owner(&connection, name, deadline), || {
        is_activatable(&connection, name, deadline)
    })
}

fn fact_from(
    owned: Result<bool, agent_desktop_core::AdapterError>,
    activatable: impl FnOnce() -> Result<bool, agent_desktop_core::AdapterError>,
) -> ServiceFact {
    match owned {
        Ok(true) => ServiceFact::Present,
        Ok(false) => match activatable() {
            Ok(true) => ServiceFact::Present,
            Ok(false) => ServiceFact::Absent,
            Err(_) => ServiceFact::Unread,
        },
        Err(_) => ServiceFact::Unread,
    }
}

fn is_activatable(
    connection: &Connection,
    name: &str,
    deadline: Deadline,
) -> Result<bool, agent_desktop_core::AdapterError> {
    within(deadline, async {
        let reply = connection
            .call_method(
                Some(BUS_DAEMON),
                BUS_DAEMON_PATH,
                Some(BUS_DAEMON),
                "ListActivatableNames",
                &(),
            )
            .await
            .map_err(|error| classify(&error))?;
        let names = reply
            .body()
            .deserialize::<Vec<String>>()
            .map_err(|error| classify(&error))?;
        Ok(names.iter().any(|listed| listed == name))
    })
}

fn has_owner(
    connection: &Connection,
    name: &str,
    deadline: Deadline,
) -> Result<bool, agent_desktop_core::AdapterError> {
    within(deadline, async {
        let reply = connection
            .call_method(
                Some(BUS_DAEMON),
                BUS_DAEMON_PATH,
                Some(BUS_DAEMON),
                "NameHasOwner",
                &(name,),
            )
            .await
            .map_err(|error| classify(&error))?;
        reply
            .body()
            .deserialize::<bool>()
            .map_err(|error| classify(&error))
    })
}

#[cfg(test)]
#[path = "session_services_tests.rs"]
mod tests;
