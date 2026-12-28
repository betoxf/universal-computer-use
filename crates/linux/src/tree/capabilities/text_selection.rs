//! Where a text node's insertion point sits, in the coordinates the toolkit
//! reports a character in. The character at the caret offset marks it; at the
//! end of the text, where toolkits report no character, the right edge of the
//! character before it does.

use super::action_read::read_node_view;
use crate::system::{SharedBus, within};
use crate::tree::interfaces::TEXT_INTERFACE;
use crate::tree::placement::extents::is_sentinel;
use crate::tree::properties::absence::{Liveness, gone_error};
use crate::tree::properties::interface_reads::SCREEN_COORDINATES;
use crate::tree::properties::node_read::{call, property};
use crate::tree::{AtspiElement, Extents};
use agent_desktop_core::{AdapterError, Deadline, NativeHandle};
use std::ops::Range;
use zbus::Connection;
use zbus::export::serde::Serialize;
use zbus::zvariant::{DynamicDeserialize, DynamicType, OwnedValue};

const MAX_TEXT_CHARACTERS: usize = 64 * 1024;

/// The caret and the selections of a text node, in code points.
pub(crate) type CaretAndSelection = (usize, Vec<Range<usize>>);

/// What the selection read needs from a text node. `Ok(None)` is a read that
/// failed on its own field; `Err` is the node or its application gone, or the
/// deadline spent.
pub(crate) trait TextSource {
    fn caret(&mut self) -> Result<Option<usize>, AdapterError>;
    fn selections(&mut self) -> Result<Option<Vec<Range<usize>>>, AdapterError>;
    fn character_count(&mut self) -> Result<Option<usize>, AdapterError>;
    fn text(&mut self, end: usize) -> Result<Option<String>, AdapterError>;
}

fn ordered(range: Range<usize>) -> Range<usize> {
    range.start.min(range.end)..range.start.max(range.end)
}

/// The selection as UTF-16 offsets over the text: the first selection, or the
/// caret as an empty range when nothing is selected (GTK4 reports no
/// selection for a bare caret). Unavailable when the text is longer than the
/// read cap, since an offset cannot be converted without all the text before
/// it, or when any part cannot be read or converted.
pub(crate) fn selection_utf16<S: TextSource>(
    source: &mut S,
) -> Result<Option<Range<usize>>, AdapterError> {
    Ok(snapshot(source)?.map(|(_, range)| range))
}

/// One read of the field: its value and the selection (or bare caret) as a
/// UTF-16 range, both taken from the same text so offsets cannot drift.
pub(crate) fn snapshot<S: TextSource>(
    source: &mut S,
) -> Result<Option<(String, Range<usize>)>, AdapterError> {
    let Some((caret, selections)) = caret_and_selection(source)? else {
        return Ok(None);
    };
    let range = selections.into_iter().next().map_or(caret..caret, ordered);
    let Some(count) = source.character_count()? else {
        return Ok(None);
    };
    if count > MAX_TEXT_CHARACTERS {
        return Ok(None);
    }
    let Some(text) = source.text(count)? else {
        return Ok(None);
    };
    let start = code_point_to_utf16(&text, range.start);
    let end = code_point_to_utf16(&text, range.end);
    Ok(start.zip(end).map(|(start, end)| (text, start..end)))
}

/// The code-point offset of a UTF-16 offset in `text`, or `None` past or
/// inside a surrogate pair.
pub(crate) fn utf16_to_code_points(text: &str, units: usize) -> Option<usize> {
    if units == 0 {
        return Some(0);
    }
    let mut seen = 0;
    for (index, character) in text.chars().enumerate() {
        seen += character.len_utf16();
        if seen == units {
            return Some(index + 1);
        }
        if seen > units {
            return None;
        }
    }
    None
}

fn caret_and_selection<S: TextSource>(
    source: &mut S,
) -> Result<Option<CaretAndSelection>, AdapterError> {
    let Some(caret) = source.caret()? else {
        return Ok(None);
    };
    Ok(source.selections()?.map(|selections| (caret, selections)))
}

pub(super) struct BusText<'a> {
    pub(super) connection: &'a Connection,
    pub(super) element: &'a AtspiElement,
    pub(super) deadline: Deadline,
}

fn settle<T>(outcome: Result<T, zbus::Error>) -> Result<Option<T>, AdapterError> {
    match outcome {
        Ok(value) => Ok(Some(value)),
        Err(error) => match gone_error(&error, Liveness::Alive) {
            Some(gone) => Err(gone),
            None => Ok(None),
        },
    }
}

impl BusText<'_> {
    fn property(&self, name: &'static str) -> Result<Option<OwnedValue>, AdapterError> {
        let read =
            async { Ok(property(self.connection, self.element, TEXT_INTERFACE, name).await) };
        within(self.deadline, read).and_then(settle)
    }

    pub(super) fn integer(&self, name: &'static str) -> Result<Option<i32>, AdapterError> {
        Ok(self
            .property(name)?
            .and_then(|value| value.downcast_ref::<i32>().ok()))
    }

    pub(super) fn call_text<T>(
        &self,
        method: &'static str,
        body: impl Serialize + DynamicType,
    ) -> Result<Option<T>, AdapterError>
    where
        T: for<'de> DynamicDeserialize<'de>,
    {
        let reply = async {
            Ok(
                call(self.connection, self.element, TEXT_INTERFACE, method, &body)
                    .await
                    .and_then(|reply| reply.body().deserialize::<T>()),
            )
        };
        within(self.deadline, reply).and_then(settle)
    }
}

impl TextSource for BusText<'_> {
    fn caret(&mut self) -> Result<Option<usize>, AdapterError> {
        Ok(self
            .integer("CaretOffset")?
            .and_then(|offset| usize::try_from(offset).ok()))
    }

    fn selections(&mut self) -> Result<Option<Vec<Range<usize>>>, AdapterError> {
        let Some(count) = self.call_text::<i32>("GetNSelections", ())? else {
            return Ok(None);
        };
        let mut found = Vec::new();
        for index in 0..count.max(0) {
            let bounds = self.call_text::<(i32, i32)>("GetSelection", (index,))?;
            let Some((start, end)) = bounds else {
                return Ok(None);
            };
            let (Ok(start), Ok(end)) = (usize::try_from(start), usize::try_from(end)) else {
                return Ok(None);
            };
            found.push(start..end);
        }
        Ok(Some(found))
    }

    fn character_count(&mut self) -> Result<Option<usize>, AdapterError> {
        Ok(self
            .integer("CharacterCount")?
            .and_then(|count| usize::try_from(count).ok()))
    }

    fn text(&mut self, end: usize) -> Result<Option<String>, AdapterError> {
        let Ok(end) = i32::try_from(end) else {
            return Ok(None);
        };
        self.call_text::<String>("GetText", (0i32, end))
    }
}

/// Whether a node may have its text read at all: it names the `Text`
/// interface and is not a secure field.
fn readable(secure: bool, interfaces: Option<&[String]>) -> bool {
    !secure && interfaces.is_some_and(|names| names.iter().any(|name| name == TEXT_INTERFACE))
}

/// The selection of a text node as UTF-16 offsets, or `None` when it is
/// unavailable. A node that is not a text node, and a secure field, are
/// unavailable without any text read.
pub(crate) fn read_selection(
    bus: &SharedBus,
    handle: &NativeHandle,
    deadline: Deadline,
) -> Result<Option<Range<usize>>, AdapterError> {
    let view = read_node_view(bus, handle, deadline)?;
    let element = crate::tree::atspi_element(handle)?;
    let connection = bus.get(deadline)?.inner().clone();
    let mut source = BusText {
        connection: &connection,
        element,
        deadline,
    };
    selection_when_readable(view.secure(), view.interfaces(), &mut source)
}

fn selection_when_readable<S: TextSource>(
    secure: bool,
    interfaces: Option<&[String]>,
    source: &mut S,
) -> Result<Option<Range<usize>>, AdapterError> {
    if !readable(secure, interfaces) {
        return Ok(None);
    }
    selection_utf16(source)
}

/// The caret and every selection of a text node in code points, the unit
/// `InsertText` takes, or `None` when either could not be read. It reads no
/// text, so the caller decides whether a secure field may be read at all.
pub(crate) fn read_caret_and_selection(
    bus: &SharedBus,
    element: &AtspiElement,
    deadline: Deadline,
) -> Result<Option<CaretAndSelection>, AdapterError> {
    let connection = bus.get(deadline)?.inner().clone();
    let supported =
        within(deadline, async {
            Ok(crate::tree::properties::interface_reads::supports(
                &connection,
                element,
                TEXT_INTERFACE,
            )
            .await)
        })
        .and_then(settle)?;
    if supported != Some(true) {
        return Ok(None);
    }
    caret_and_selection(&mut BusText {
        connection: &connection,
        element,
        deadline,
    })
}

const CARET_WIDTH: i32 = 2;
const MIN_CARET_HEIGHT: i32 = 10;

fn usable(rect: Option<Extents>) -> Option<Extents> {
    rect.filter(|rect| rect.height > 0 && !is_sentinel(*rect))
}

/// The caret drawn from the character at the offset, or else from the
/// character before it.
pub(crate) fn caret_from(at: Option<Extents>, before: Option<Extents>) -> Option<Extents> {
    let (x, y, height) = match (usable(at), usable(before)) {
        (Some(at), _) => (at.x, at.y, at.height),
        (None, Some(before)) => (before.x.checked_add(before.width)?, before.y, before.height),
        (None, None) => return None,
    };
    Some(Extents {
        x,
        y,
        width: CARET_WIDTH,
        height: height.max(MIN_CARET_HEIGHT),
    })
}

/// The insertion point of a text node on the screen. `None` when the node
/// places none there; a node without the `Text` interface answers `None` too.
pub(crate) fn read_caret(
    connection: &zbus::Connection,
    element: &AtspiElement,
    deadline: Deadline,
) -> Result<Option<Extents>, AdapterError> {
    let text = BusText {
        connection,
        element,
        deadline,
    };
    let Some(offset) = text.integer("CaretOffset")?.filter(|offset| *offset >= 0) else {
        return Ok(None);
    };
    let character = |at: i32| -> Result<Option<Extents>, AdapterError> {
        Ok(text
            .call_text::<(i32, i32, i32, i32)>("GetCharacterExtents", (at, SCREEN_COORDINATES))?
            .map(|(x, y, width, height)| Extents {
                x,
                y,
                width,
                height,
            }))
    };
    let at = character(offset)?;
    let before = match (usable(at), offset) {
        (None, 1..) => character(offset - 1)?,
        _ => None,
    };
    Ok(caret_from(at, before))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextUnitError {
    TooLong,
}

fn length_as_i32(length: usize) -> Result<i32, TextUnitError> {
    i32::try_from(length).map_err(|_| TextUnitError::TooLong)
}

/// The UTF-8 byte length of `text`, the length `InsertText` takes. A length
/// above `i32::MAX` cannot be sent and is refused.
pub(crate) fn utf8_len(text: &str) -> Result<i32, TextUnitError> {
    length_as_i32(text.len())
}

/// The unit a toolkit counts the `length` argument of `InsertText` in. ATK
/// counts bytes, which GTK follows; Qt's bridge reads the argument as UTF-16
/// units and reads past the text when it is larger, so it needs its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LengthUnit {
    Utf8Bytes,
    Utf16Units,
}

/// The `InsertText` length of `text` in `unit`.
pub(crate) fn insert_length(text: &str, unit: LengthUnit) -> Result<i32, TextUnitError> {
    match unit {
        LengthUnit::Utf8Bytes => utf8_len(text),
        LengthUnit::Utf16Units => length_as_i32(text.encode_utf16().count()),
    }
}

/// The UTF-16 offset of the code point at `offset`, or `None` past the end.
/// An offset equal to the code-point count is the end of the text.
pub(crate) fn code_point_to_utf16(text: &str, offset: usize) -> Option<usize> {
    let mut units = 0;
    let mut points = text.chars();
    for _ in 0..offset {
        units += points.next()?.len_utf16();
    }
    Some(units)
}

#[cfg(test)]
#[path = "text_selection_tests.rs"]
mod text_selection_tests;

#[cfg(test)]
#[path = "text_caret_tests.rs"]
mod text_caret_tests;

#[cfg(test)]
#[path = "text_units_tests.rs"]
mod text_units_tests;
