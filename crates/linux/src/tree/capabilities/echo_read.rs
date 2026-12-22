//! Batched AT-SPI text and selection readback for echo-paced typing. Checks
//! readability once before typing and pipelines the Text interface queries over
//! the cached session connection on each poll.

use std::ops::Range;

use agent_desktop_core::{AdapterError, Deadline, NativeHandle};
use futures_util::future::{join, join3};
use zbus::Connection;
use zbus::zvariant::OwnedValue;

use super::action_read::read_node_view;
use super::text_selection::code_point_to_utf16;
use crate::system::{SharedBus, within};
use crate::tree::AtspiElement;
use crate::tree::interfaces::TEXT_INTERFACE;
use crate::tree::properties::absence::{Liveness, gone_error};
use crate::tree::properties::node_read::{call, property};

const MAX_TEXT_CHARACTERS: usize = 64 * 1024;

/// A prepared AT-SPI echo reader whose target was verified non-secure and
/// `Text`-capable once before the first chunk.
pub(crate) struct EchoProbe {
    connection: Connection,
    element: AtspiElement,
    request_chars: usize,
    baseline_read: bool,
}

impl EchoProbe {
    /// Checks once whether the element is a non-secure `Text` node and caches
    /// the accessibility connection for subsequent polls.
    pub(crate) fn prepare(
        bus: &SharedBus,
        handle: &NativeHandle,
        request_chars: usize,
        deadline: Deadline,
    ) -> Result<Option<Self>, AdapterError> {
        let view = read_node_view(bus, handle, deadline)?;
        let readable = !view.secure()
            && view
                .interfaces()
                .is_some_and(|names| names.iter().any(|name| name == TEXT_INTERFACE));
        if !readable {
            return Ok(None);
        }
        let element = crate::tree::atspi_element(handle)?.clone();
        let connection = bus.get(deadline)?.inner().clone();
        Ok(Some(Self {
            connection,
            element,
            request_chars,
            baseline_read: false,
        }))
    }

    /// Reads value and selection (or bare caret) as a UTF-16 range using two
    /// pipelined D-Bus round-trips. The baseline read is capped at
    /// `MAX_TEXT_CHARACTERS`; subsequent polls add the request's length so
    /// appending text across the baseline cap keeps echoing to completion.
    pub(crate) fn read(
        &mut self,
        deadline: Deadline,
    ) -> Result<Option<(String, Range<usize>)>, AdapterError> {
        let limit = if self.baseline_read {
            MAX_TEXT_CHARACTERS.saturating_add(self.request_chars)
        } else {
            MAX_TEXT_CHARACTERS
        };
        let result = within(
            deadline,
            read_pipelined(&self.connection, &self.element, limit),
        )?;
        if result.is_some() {
            self.baseline_read = true;
        }
        Ok(result)
    }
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

async fn prop_i32(
    connection: &Connection,
    element: &AtspiElement,
    name: &'static str,
) -> Result<Option<i32>, AdapterError> {
    let value: Option<OwnedValue> =
        settle(property(connection, element, TEXT_INTERFACE, name).await)?;
    Ok(value.and_then(|v| v.downcast_ref::<i32>().ok()))
}

async fn read_pipelined(
    connection: &Connection,
    element: &AtspiElement,
    max_chars: usize,
) -> Result<Option<(String, Range<usize>)>, AdapterError> {
    let (caret, n_sel, count) = join3(
        prop_i32(connection, element, "CaretOffset"),
        async {
            settle(
                call(connection, element, TEXT_INTERFACE, "GetNSelections", &())
                    .await
                    .and_then(|reply| reply.body().deserialize::<i32>()),
            )
        },
        prop_i32(connection, element, "CharacterCount"),
    )
    .await;
    let Some(caret) = caret?.and_then(|v| usize::try_from(v).ok()) else {
        return Ok(None);
    };
    let Some(n_sel) = n_sel? else {
        return Ok(None);
    };
    let Some(count) = count?.and_then(|v| usize::try_from(v).ok()) else {
        return Ok(None);
    };
    if count > max_chars {
        return Ok(None);
    }
    let Ok(end) = i32::try_from(count) else {
        return Ok(None);
    };
    let text_fut = async {
        settle(
            call(connection, element, TEXT_INTERFACE, "GetText", &(0i32, end))
                .await
                .and_then(|reply| reply.body().deserialize::<String>()),
        )
    };
    let sel_fut = async {
        if n_sel <= 0 {
            return Ok::<Option<Option<Range<usize>>>, AdapterError>(Some(None));
        }
        if n_sel > 1 {
            return Ok(None);
        }
        let bounds = settle(
            call(
                connection,
                element,
                TEXT_INTERFACE,
                "GetSelection",
                &(0i32,),
            )
            .await
            .and_then(|reply| reply.body().deserialize::<(i32, i32)>()),
        )?;
        let Some((start, stop)) = bounds else {
            return Ok(None);
        };
        let (Ok(start), Ok(stop)) = (usize::try_from(start), usize::try_from(stop)) else {
            return Ok(None);
        };
        Ok(Some(Some(start.min(stop)..start.max(stop))))
    };
    let (text, selected) = join(text_fut, sel_fut).await;
    let Some(text) = text? else {
        return Ok(None);
    };
    let Some(selected) = selected? else {
        return Ok(None);
    };
    let range = selected.unwrap_or(caret..caret);
    let start = code_point_to_utf16(&text, range.start);
    let stop = code_point_to_utf16(&text, range.end);
    Ok(start.zip(stop).map(|(start, stop)| (text, start..stop)))
}
