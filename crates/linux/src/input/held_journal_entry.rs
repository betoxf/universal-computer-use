use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::input::keyboard::keymap_edit::KeymapEdit;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct StaleEntry {
    pub(super) path: PathBuf,
    pub(crate) keys: Vec<u8>,
    pub(crate) buttons: Vec<u8>,
    pub(crate) remaps: Vec<KeymapEdit>,
    pub(crate) keysyms: Vec<u32>,
    pub(crate) evdev_buttons: Vec<u32>,
}

impl StaleEntry {
    /// The entry a record names, or `None` when a list is missing or holds a
    /// value that does not read as its code: releasing the codes that read and
    /// removing the record would leave the others held with no record.
    pub(super) fn parse(path: &Path, value: &Value) -> Option<Self> {
        Some(Self {
            path: path.to_path_buf(),
            keys: codes(value, "keys")?,
            buttons: codes(value, "buttons")?,
            remaps: remaps(value)?,
            keysyms: codes(value, "keysyms")?,
            evdev_buttons: codes(value, "evdev_buttons")?,
        })
    }

    /// Whether the record names anything held or remapped. A call killed
    /// between `arm` and its first down edge leaves an empty record.
    pub(crate) fn holds_anything(&self) -> bool {
        !(self.keys.is_empty()
            && self.buttons.is_empty()
            && self.remaps.is_empty()
            && self.keysyms.is_empty()
            && self.evdev_buttons.is_empty())
    }
}

fn codes<T: TryFrom<u64>>(value: &Value, field: &str) -> Option<Vec<T>> {
    value[field]
        .as_array()?
        .iter()
        .map(|code| code.as_u64().and_then(|code| T::try_from(code).ok()))
        .collect()
}

fn remaps(value: &Value) -> Option<Vec<KeymapEdit>> {
    value["remaps"]
        .as_array()?
        .iter()
        .map(|edit| {
            let keycode = u8::try_from(edit["keycode"].as_u64()?).ok()?;
            let keysyms = edit["keysyms"]
                .as_array()?
                .iter()
                .map(|keysym| u32::try_from(keysym.as_u64()?).ok())
                .collect::<Option<Vec<u32>>>()?;
            Some(KeymapEdit { keycode, keysyms })
        })
        .collect()
}
