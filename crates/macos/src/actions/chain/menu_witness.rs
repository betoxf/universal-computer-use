//! Detects whether a menu opened, so an unverified menu rung can settle.

use agent_desktop_core::{Deadline, DeliveryObservation, DeliveryOutcome};

use crate::tree::AXElement;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuOpener {
    MenuBarItem,
    SubmenuItem,
}

pub(crate) fn target_opens_menu(element: &AXElement, deadline: Deadline) -> Option<MenuOpener> {
    let role = crate::tree::surface_read::string(element, "AXRole", deadline)
        .ok()
        .flatten();
    opens_menu(role.as_deref(), || {
        crate::tree::surface_read::elements(element, "AXChildren", deadline)
            .ok()
            .is_some_and(|children| {
                children.iter().any(|child| {
                    crate::tree::surface_read::string(child, "AXRole", deadline)
                        .ok()
                        .flatten()
                        .as_deref()
                        == Some("AXMenu")
                })
            })
    })
}

fn opens_menu(role: Option<&str>, has_menu_child: impl FnOnce() -> bool) -> Option<MenuOpener> {
    match role {
        Some("AXMenuBarItem") => Some(MenuOpener::MenuBarItem),
        Some("AXMenuItem") if has_menu_child() => Some(MenuOpener::SubmenuItem),
        _ => None,
    }
}

/// Settles a menu-open rung that was sent without a read-back by asking the
/// application whether a menu opened: one that opened ends the ladder as
/// verified, one that did not lets the next rung run.
pub(crate) fn witness_menu_open<'a>(
    mut rung: agent_desktop_core::ChainRung<'a>,
    element: &'a AXElement,
    opener: MenuOpener,
    deadline: Deadline,
) -> agent_desktop_core::ChainRung<'a> {
    let mut run = std::mem::replace(
        &mut rung.run,
        Box::new(|| Ok(DeliveryOutcome::NotDelivered)),
    );
    rung.run = Box::new(move || {
        let outcome = run()?;
        Ok(settle_by_menu_witness(outcome, || {
            let pid = (opener == MenuOpener::MenuBarItem)
                .then(|| crate::system::app::app_ops::pid_from_element(element, deadline))
                .flatten();
            menu_opened_by(element, opener, pid, deadline)
        }))
    });
    rung
}

/// An unverified send is settled by the menu witness: a menu that opened makes
/// it verified and a menu that did not makes it undelivered, so the next rung
/// of the ladder runs. A witness that cannot be read, and every other outcome,
/// keep the outcome as it is.
pub(crate) fn settle_by_menu_witness(
    outcome: DeliveryOutcome,
    menu_opened: impl FnOnce() -> Option<bool>,
) -> DeliveryOutcome {
    if outcome != DeliveryOutcome::Delivered(DeliveryObservation::Unverified) {
        return outcome;
    }
    match menu_opened() {
        Some(true) => DeliveryOutcome::Delivered(DeliveryObservation::Verified),
        Some(false) => DeliveryOutcome::NotDelivered,
        None => outcome,
    }
}

fn witness_reading(
    own: Option<bool>,
    opener: MenuOpener,
    app_menu_open: impl FnOnce() -> bool,
) -> Option<bool> {
    match opener {
        MenuOpener::SubmenuItem => own,
        MenuOpener::MenuBarItem => match own {
            Some(true) => Some(true),
            own => {
                if app_menu_open() {
                    Some(true)
                } else {
                    own
                }
            }
        },
    }
}

/// Polls for the menu opened by the target, using the application menu only for menu-bar items.
fn menu_opened_by(
    element: &AXElement,
    opener: MenuOpener,
    pid: Option<i32>,
    deadline: Deadline,
) -> Option<bool> {
    deadline.poll_until(
        std::time::Duration::from_millis(600),
        std::time::Duration::from_millis(25),
        || {
            witness_reading(
                crate::actions::owned_menu::menu_open(element, deadline),
                opener,
                || pid.is_some_and(|pid| menu_probe(pid, deadline)),
            )
        },
        |opened| *opened != Some(false),
    )
}

pub(crate) fn wait_for_new_menu(pid: i32, deadline: Deadline) -> bool {
    deadline.poll_until(
        std::time::Duration::from_millis(600),
        std::time::Duration::from_millis(25),
        || menu_probe(pid, deadline),
        |opened| *opened,
    )
}

/// An application in menu tracking stops answering child reads, so a failed
/// probe is the expected shape of "a menu is up" rather than an application
/// fault. Verification must never turn a delivered action into an error.
pub(crate) fn menu_probe(pid: i32, deadline: Deadline) -> bool {
    crate::tree::surfaces::is_menu_open(pid, deadline).unwrap_or(false)
}

#[cfg(test)]
#[path = "menu_witness_tests.rs"]
mod tests;
