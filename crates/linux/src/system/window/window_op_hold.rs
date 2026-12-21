use std::path::{Path, PathBuf};

use agent_desktop_core::{
    AdapterError, Deadline, DeliverySemantics, ErrorCode, InteractionPolicy, Rect, WindowInfo,
    WindowOp,
};
use serde_json::{Value, json};

use super::window_op::{CONFIRM_PAUSE, NUDGE, WindowTxn, apply};
use super::window_op_verdict::{POSITION_TOLERANCE, refused, unreadable};
use crate::system::app::app_names::{
    RuntimeTextStore, instance_stem, read_private, write_private_atomically,
};
use crate::system::focus::restore_minimized::{Lifted, still_hidden};
use crate::system::x11::X11Read;
use crate::system::x11::control::control_send::WindowWrite;
use crate::system::x11::control::window_facts::WindowFacts;
use crate::tree::Extents;

pub(in crate::system) fn confirm_rectangle(
    txn: &WindowTxn,
    client: u32,
    first: WindowFacts,
    deadline: Deadline,
) -> (bool, Option<WindowFacts>) {
    if deadline.remaining() < CONFIRM_PAUSE {
        return (false, Some(first));
    }
    std::thread::sleep(CONFIRM_PAUSE);
    let next = txn.facts(client).ready();
    let stable = !deadline.is_expired() && next.is_some_and(|next| next.client == first.client);
    (stable, next)
}

/// Puts the client at `place`, with a second try through a place 40 px away
/// where the manager skips a move to the place it believes the window holds.
pub(in crate::system) fn move_client(
    txn: &WindowTxn,
    win: &WindowInfo,
    client: u32,
    place: Extents,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    let back = move_to(place.x, place.y);
    let there = matches!(
        txn.facts(client),
        X11Read::Ready(facts)
            if (facts.client.x - place.x).abs() <= POSITION_TOLERANCE
                && (facts.client.y - place.y).abs() <= POSITION_TOLERANCE
                && confirm_rectangle(txn, client, facts, deadline).0
    );
    if !there && apply(txn, win, client, &back, deadline).is_err() {
        let _ = apply(
            txn,
            win,
            client,
            &move_to(place.x + NUDGE, place.y),
            deadline,
        );
        apply(txn, win, client, &back, deadline)?;
    }
    Ok(())
}

pub(in crate::system) fn give_back_place(
    txn: &WindowTxn,
    win: &WindowInfo,
    client: u32,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    let Some(place) = txn.remembered(win, client) else {
        return Ok(());
    };
    move_client(txn, win, client, place, deadline)?;
    txn.remember(win, client, None);
    Ok(())
}

/// Whether a window of `size` can sit at `place` on one display. A window the
/// displays cannot hold there is placed by the manager as it likes, so the
/// place it was given is no measure of it. Without a display list the place is
/// taken to hold it.
pub(in crate::system) fn holds_place(place: &Extents, size: &Extents, displays: &[Rect]) -> bool {
    displays.is_empty()
        || displays.iter().any(|display| {
            f64::from(place.x) >= display.x
                && f64::from(place.y) >= display.y
                && f64::from(place.x) + f64::from(size.width) <= display.x + display.width
                && f64::from(place.y) + f64::from(size.height) <= display.y + display.height
        })
}

pub(in crate::system) fn is_resize(write: &WindowWrite) -> bool {
    matches!(
        write,
        WindowWrite::MoveResize {
            x: None,
            y: None,
            width: Some(_),
            height: Some(_)
        }
    )
}

pub(in crate::system) fn move_to(x: i32, y: i32) -> WindowWrite {
    WindowWrite::MoveResize {
        x: Some(x),
        y: Some(y),
        width: None,
        height: None,
    }
}

pub(in crate::system) fn remember_place(txn: &WindowTxn, win: &WindowInfo, client: u32) {
    if let X11Read::Ready(facts) = txn.facts(client)
        && !facts.maximized_vertical
        && !facts.maximized_horizontal
        && !facts.hidden
    {
        txn.remember(win, client, Some(facts.client));
    }
}

pub(in crate::system) fn read_before(
    txn: &WindowTxn,
    client: u32,
) -> Result<WindowFacts, AdapterError> {
    match txn.facts(client) {
        X11Read::Ready(facts) => Ok(facts),
        _ => Err(unreadable()),
    }
}

pub(in crate::system) fn restore(
    txn: &WindowTxn,
    win: &WindowInfo,
    client: u32,
    policy: InteractionPolicy,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    let mut current = read_before(txn, client)?;
    if current.hidden && txn.caps.wayland_desktop() {
        return Err(refused(
            ErrorCode::ActionNotSupported,
            "wayland_session",
            "A Wayland compositor refuses to show a minimized window for another client",
            "Show the window yourself, for example from the overview",
        ));
    }
    if current.hidden {
        WindowOp::require_unminimize_allowed(policy)?;
        if let Lifted::StillHidden { manager } = txn.lift(client)? {
            return Err(still_hidden(&manager, txn.overview_open() == Some(true)));
        }
        current = read_before(txn, client)
            .map_err(|error| error.with_disposition(DeliverySemantics::delivered_unverified()))?;
    }
    if !current.maximized_vertical && !current.maximized_horizontal {
        return give_back_place(txn, win, client, deadline);
    }
    apply(
        txn,
        win,
        client,
        &WindowWrite::SetMaximized(false),
        deadline,
    )?;
    give_back_place(txn, win, client, deadline)
}

const PLACE_DIR: &str = "agent-desktop-window-places";
const STALE_PENDING: std::time::Duration = std::time::Duration::from_secs(60);

/// The client rectangles windows had before they were maximized, kept in a
/// private directory of the runtime dir (mode 0700, files 0600). An entry is
/// keyed by the window id and the start-time token of the owning process, so
/// a reused window id never matches, and entries of processes that are gone
/// are dropped on every save.
pub(in crate::system) struct PlaceStore(RuntimeTextStore);

impl PlaceStore {
    pub(in crate::system) fn in_runtime_dir() -> Option<Self> {
        RuntimeTextStore::in_runtime_dir(PLACE_DIR).map(Self)
    }

    #[cfg(test)]
    pub(in crate::system) fn at(dir: PathBuf) -> Self {
        Self(RuntimeTextStore::at(dir))
    }

    fn stem(window: u32, instance: &str) -> String {
        format!("{}.json", instance_stem(window, instance))
    }

    fn path(&self, window: u32, instance: &str) -> PathBuf {
        self.0.dir().join(Self::stem(window, instance))
    }

    pub(in crate::system) fn save(
        &self,
        window: u32,
        pid: u32,
        instance: &str,
        place: Extents,
        alive: &dyn Fn(u32, &str) -> bool,
    ) -> std::io::Result<()> {
        self.sweep(alive);
        let record = json!({
            "pid": pid,
            "instance": instance,
            "x": place.x,
            "y": place.y,
            "width": place.width,
            "height": place.height,
        });
        write_private_atomically(
            self.0.dir(),
            &self.path(window, instance),
            record.to_string().as_bytes(),
        )
    }

    pub(in crate::system) fn load(&self, window: u32, instance: &str) -> Option<Extents> {
        let value: Value =
            serde_json::from_slice(&read_private(&self.path(window, instance))?).ok()?;
        let field = |name: &str| i32::try_from(value[name].as_i64()?).ok();
        (value["instance"].as_str() == Some(instance)).then_some(())?;
        Some(Extents {
            x: field("x")?,
            y: field("y")?,
            width: field("width")?,
            height: field("height")?,
        })
    }

    pub(in crate::system) fn forget(&self, window: u32, instance: &str) {
        self.0.forget(&Self::stem(window, instance));
    }

    fn sweep(&self, alive: &dyn Fn(u32, &str) -> bool) {
        let Ok(listing) = std::fs::read_dir(self.0.dir()) else {
            return;
        };
        for file in listing.flatten() {
            let path = file.path();
            if is_stale_pending(&path) {
                let _ = std::fs::remove_file(&path);
                continue;
            }
            if !is_record(&path) {
                continue;
            }
            let owner = read_private(&path)
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                .and_then(|value| {
                    let pid = u32::try_from(value["pid"].as_u64()?).ok()?;
                    Some((pid, value["instance"].as_str()?.to_owned()))
                });
            if owner.is_none_or(|(pid, instance)| !alive(pid, &instance)) {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

fn is_stale_pending(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == "tmp")
        && std::fs::metadata(path)
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age >= STALE_PENDING)
}

fn is_record(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension == "json")
}

/// The client-side shadow of a window as left, top, right, bottom. A window
/// operation speaks the rectangle `list-windows` reports, the window without
/// its shadow, while the manager places the X11 client, which includes it.
pub(in crate::system) type Shadow = (i32, i32, i32, i32);

fn grown(side: u32, before: i32, after: i32) -> u32 {
    let total = i64::from(side) + i64::from(before) + i64::from(after);
    u32::try_from(total.max(0)).unwrap_or(u32::MAX)
}

/// The write for the client that asks for the visible rectangle `write` names.
pub(in crate::system) fn to_client(write: WindowWrite, shadow: Shadow) -> WindowWrite {
    let (left, top, right, bottom) = shadow;
    match write {
        WindowWrite::MoveResize {
            x,
            y,
            width,
            height,
        } => WindowWrite::MoveResize {
            x: x.map(|x| x.saturating_sub(left)),
            y: y.map(|y| y.saturating_sub(top)),
            width: width.map(|width| grown(width, left, right)),
            height: height.map(|height| grown(height, top, bottom)),
        },
        other => other,
    }
}

fn shift(object: &mut Value, key: &str, by: i64) {
    if let Some(number) = object.get(key).and_then(Value::as_i64) {
        object[key] = Value::from(number + by);
    }
}

/// Rewrites a client rectangle into the visible window's rectangle, the one
/// the caller asked in and `list-windows` reports.
pub(in crate::system) fn visible_of(mut rectangle: Value, shadow: Shadow) -> Value {
    let (left, top, right, bottom) = shadow;
    shift(&mut rectangle, "x", i64::from(left));
    shift(&mut rectangle, "y", i64::from(top));
    shift(&mut rectangle, "width", -i64::from(left) - i64::from(right));
    shift(
        &mut rectangle,
        "height",
        -i64::from(top) - i64::from(bottom),
    );
    rectangle
}

/// Rewrites the client rectangles of an error back into the visible window's.
pub(in crate::system) fn to_visible(mut error: AdapterError, shadow: Shadow) -> AdapterError {
    let Some(details) = error.details.as_mut() else {
        return error;
    };
    for key in ["requested", "observed"] {
        if let Some(rectangle) = details.get_mut(key) {
            *rectangle = visible_of(rectangle.take(), shadow);
        }
    }
    error
}

#[cfg(test)]
#[path = "window_op_store_tests.rs"]
mod store_tests;
