//! Windows on another Space. `AXWindows` lists only the windows of the current
//! Space, but such a window is still a live accessibility element: its token is
//! the process id, a fixed marker and a small element id. Scanning that id
//! range recovers the windows the caller already knows exist (from the window
//! server) without switching Spaces, taking focus or moving the pointer.

use agent_desktop_core::{AdapterError, Deadline, ErrorCode};
use rustc_hash::FxHashSet;
use std::time::Duration;

use super::AXElement;

const TOKEN_ID_LIMIT: u64 = 1000;
const ID_READ_BUDGET: Duration = Duration::from_millis(50);
const SCAN_BUDGET: Duration = Duration::from_millis(500);

enum IdReading<T> {
    Absent,
    Window(i64, T),
}

/// The windows among `numbers` that sit on another Space, as accessibility
/// elements. A number the window server puts on no Space, or on the active one,
/// is never scanned for, so an app with only hidden helper windows costs nothing.
pub(crate) fn recover(pid: i32, numbers: &[i64], deadline: Deadline) -> Vec<(i64, AXElement)> {
    let wanted = crate::system::window::window_spaces::on_another_space(numbers)
        .into_iter()
        .collect::<FxHashSet<_>>();
    if wanted.is_empty() {
        return Vec::new();
    }
    let scan_deadline = deadline.capped(SCAN_BUDGET.min(deadline.remaining() / 2));
    scan(&wanted, TOKEN_ID_LIMIT, |id| {
        read_id(pid, id, scan_deadline.capped(ID_READ_BUDGET))
    })
}

fn scan<T>(
    wanted: &FxHashSet<i64>,
    limit: u64,
    mut read: impl FnMut(u64) -> Result<IdReading<T>, AdapterError>,
) -> Vec<(i64, T)> {
    let mut found: Vec<(i64, T)> = Vec::new();
    for id in 0..limit {
        if found.len() == wanted.len() {
            break;
        }
        match read(id) {
            Ok(IdReading::Window(number, element))
                if wanted.contains(&number) && !found.iter().any(|(seen, _)| *seen == number) =>
            {
                found.push((number, element));
            }
            Ok(_) => {}
            Err(error) if is_absent_id(&error) => {}
            Err(_) => break,
        }
    }
    found
}

fn is_absent_id(error: &AdapterError) -> bool {
    error.code == ErrorCode::StaleRef
}

fn read_id(pid: i32, id: u64, deadline: Deadline) -> Result<IdReading<AXElement>, AdapterError> {
    let Some(element) = super::resolve::retained::element_from_bytes(&token_bytes(pid, id)) else {
        return Ok(IdReading::Absent);
    };
    let role = super::surface_read::string(&element, "AXRole", deadline)?;
    if role.as_deref() != Some("AXWindow") {
        return Ok(IdReading::Absent);
    }
    let number =
        crate::system::window::window_resolve::ax_window_id_with_deadline(&element, deadline)?;
    Ok(match number {
        Some(number) => IdReading::Window(number, element),
        None => IdReading::Absent,
    })
}

/// The token layout of an accessibility element: process id, four zero bytes,
/// the `coco` marker, then the 64-bit element id.
fn token_bytes(pid: i32, id: u64) -> [u8; 20] {
    let mut token = [0_u8; 20];
    token[0..4].copy_from_slice(&pid.to_ne_bytes());
    token[8..12].copy_from_slice(&0x636f_636f_i32.to_ne_bytes());
    token[12..20].copy_from_slice(&id.to_ne_bytes());
    token
}

#[cfg(test)]
#[path = "off_space_windows_tests.rs"]
mod tests;
