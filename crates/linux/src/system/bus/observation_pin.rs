use std::cell::RefCell;

use zbus::blocking::Connection;

struct Pin {
    bus: usize,
    connection: Option<Connection>,
}

thread_local! {
    static PINS: RefCell<Vec<Pin>> = const { RefCell::new(Vec::new()) };
}

pub(super) struct Scope {
    owns: bool,
}

impl Drop for Scope {
    fn drop(&mut self) {
        if self.owns {
            PINS.with(|pins| pins.borrow_mut().pop());
        }
    }
}

pub(super) fn enter(bus: usize) -> Scope {
    PINS.with(|pins| {
        let mut pins = pins.borrow_mut();
        let owns = pins.iter().all(|pin| pin.bus != bus);
        if owns {
            pins.push(Pin {
                bus,
                connection: None,
            });
        }
        Scope { owns }
    })
}

pub(super) fn held(bus: usize) -> Option<Connection> {
    PINS.with(|pins| {
        pins.borrow()
            .iter()
            .find(|pin| pin.bus == bus)
            .and_then(|pin| pin.connection.clone())
    })
}

pub(super) fn hold(bus: usize, connection: &Connection) {
    PINS.with(|pins| {
        if let Some(pin) = pins.borrow_mut().iter_mut().find(|pin| pin.bus == bus) {
            pin.connection = Some(connection.clone());
        }
    });
}
