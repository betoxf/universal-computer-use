//! Where an unnamed table cell sits and what its row says. A toolkit that
//! draws a toggle or an icon in a cell gives the cell no name, so every such
//! cell of a table looks like its twins. The cell's row and column, kept beside
//! the text of the other cells in its row, tell the cells apart and tie the
//! ref to its row: a row that moved no longer matches.

use super::absence::Liveness;
use super::node_read::{
    ACCESSIBLE_ID, CHILD_COUNT, NAME, call, count_value, deserialize, field, get_one,
    is_null_object, property, string_value,
};
use crate::tree::element::child_list::child_address_of;
use crate::tree::element::child_view::ChildSlots;
use crate::tree::interfaces::TABLE_INTERFACE;
use crate::tree::{AtspiElement, Field};
use agent_desktop_core::AdapterError;
use zbus::Connection;
use zbus::zvariant::{OwnedValue, Structure, Value};

const TABLE_CELL_INTERFACE: &str = "org.a11y.atspi.TableCell";

/// The zero-based row and column of a cell that spans one row and one column,
/// the first text found in the other cells of its row, and the accessible id
/// of its table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CellPlace {
    pub(crate) row: u32,
    pub(crate) column: u32,
    pub(crate) row_text: String,
    pub(crate) table_id: String,
}

pub(in crate::tree) fn is_table_cell(interfaces: &Field<Vec<String>>) -> bool {
    interfaces.lists(TABLE_CELL_INTERFACE)
}

/// The cell's index on one axis, when the platform reports a single-step span.
pub(crate) fn single_index(index: i32, span: i32) -> Option<u32> {
    (span == 1).then(|| u32::try_from(index).ok()).flatten()
}

/// The first non-blank text of the cells in one row, other than the cell at
/// `own_column`, taken in column order.
pub(crate) fn first_row_text<'a>(
    own_column: usize,
    cells: impl IntoIterator<Item = &'a str>,
) -> Option<String> {
    cells
        .into_iter()
        .enumerate()
        .filter(|(column, _)| *column != own_column)
        .map(|(_, text)| text.trim())
        .find(|text| !text.is_empty())
        .map(str::to_owned)
}

pub(crate) fn address_of(value: OwnedValue) -> Option<(String, String)> {
    let structure = Structure::try_from(value).ok()?;
    match structure.fields() {
        [Value::Str(bus), Value::ObjectPath(path)]
            if !is_null_object(bus.as_str(), path.as_str()) =>
        {
            Some((bus.to_string(), path.to_string()))
        }
        _ => None,
    }
}

async fn read_span(
    connection: &Connection,
    cell: &AtspiElement,
    liveness: Liveness,
) -> Result<Option<(u32, u32)>, AdapterError> {
    let reply = call(
        connection,
        cell,
        TABLE_CELL_INTERFACE,
        "GetRowColumnSpan",
        &(),
    )
    .await;
    let read = field(deserialize::<(i32, i32, i32, i32)>(reply), liveness)?;
    Ok(read.present().and_then(|(row, column, rows, columns)| {
        Some((single_index(*row, *rows)?, single_index(*column, *columns)?))
    }))
}

async fn read_table(
    connection: &Connection,
    cell: &AtspiElement,
    liveness: Liveness,
) -> Result<Option<AtspiElement>, AdapterError> {
    Ok(
        read_property::<OwnedValue>(connection, cell, TABLE_CELL_INTERFACE, "Table", liveness)
            .await?
            .and_then(address_of)
            .map(|(bus, path)| AtspiElement::new(bus, path, cell.pid())),
    )
}

async fn read_column_count(
    connection: &Connection,
    table: &AtspiElement,
    liveness: Liveness,
) -> Result<i32, AdapterError> {
    Ok(
        read_property::<i32>(connection, table, TABLE_INTERFACE, "NColumns", liveness)
            .await?
            .unwrap_or(0),
    )
}

async fn read_address(
    connection: &Connection,
    element: &AtspiElement,
    interface: &str,
    method: &str,
    body: &(impl zbus::export::serde::Serialize + zbus::zvariant::DynamicType),
    liveness: Liveness,
) -> Result<Option<AtspiElement>, AdapterError> {
    let reply = call(connection, element, interface, method, body).await;
    Ok(child_address_of(reply, liveness)?
        .map(|(bus, path)| AtspiElement::new(bus, path, element.pid())))
}

async fn name_text(
    connection: &Connection,
    element: &AtspiElement,
    liveness: Liveness,
) -> Result<String, AdapterError> {
    let name = get_one(connection, element, NAME, string_value, liveness).await?;
    Ok(name.non_blank().cloned().unwrap_or_default())
}

async fn cell_text(
    connection: &Connection,
    cell: &AtspiElement,
    liveness: Liveness,
) -> Result<String, AdapterError> {
    let own = name_text(connection, cell, liveness).await?;
    if !own.trim().is_empty() {
        return Ok(own);
    }
    let children = get_one(connection, cell, CHILD_COUNT, count_value, liveness).await?;
    for index in 0..children.present().copied().unwrap_or(0) {
        let child = read_address(
            connection,
            cell,
            crate::system::ACCESSIBLE_INTERFACE,
            "GetChildAtIndex",
            &(index,),
            liveness,
        )
        .await?;
        let Some(child) = child else { break };
        let text = name_text(connection, &child, liveness).await?;
        if !text.trim().is_empty() {
            return Ok(text);
        }
    }
    Ok(String::new())
}

/// What the table itself says about a row: its description, else the name of
/// its row header. A toolkit that reports neither leaves this empty.
async fn read_row_label(
    connection: &Connection,
    table: &AtspiElement,
    row: i32,
    liveness: Liveness,
) -> Result<Option<String>, AdapterError> {
    let reply = call(
        connection,
        table,
        TABLE_INTERFACE,
        "GetRowDescription",
        &(row,),
    )
    .await;
    let described = field(deserialize::<String>(reply), liveness)?;
    if let Some(text) = described.non_blank() {
        return Ok(Some(text.trim().to_owned()));
    }
    let header = read_address(
        connection,
        table,
        TABLE_INTERFACE,
        "GetRowHeader",
        &(row,),
        liveness,
    )
    .await?;
    let Some(header) = header else {
        return Ok(None);
    };
    let text = cell_text(connection, &header, liveness).await?;
    Ok((!text.trim().is_empty()).then(|| text.trim().to_owned()))
}

/// The place of `cell`, or nothing when the platform does not report a
/// single-step position, its table, or any text in the cell's row.
pub(in crate::tree) async fn read_cell_place(
    connection: &Connection,
    cell: &AtspiElement,
    liveness: Liveness,
) -> Result<Option<CellPlace>, AdapterError> {
    let Some((row, column)) = read_span(connection, cell, liveness).await? else {
        return Ok(None);
    };
    let Some(table) = read_table(connection, cell, liveness).await? else {
        return Ok(None);
    };
    let table_id = get_one(connection, &table, ACCESSIBLE_ID, string_value, liveness)
        .await?
        .non_blank()
        .map(|id| id.trim().to_owned())
        .unwrap_or_default();
    let Ok(table_row) = i32::try_from(row) else {
        return Ok(None);
    };
    if let Some(row_text) = read_row_label(connection, &table, table_row, liveness).await? {
        return Ok(Some(CellPlace {
            row,
            column,
            row_text,
            table_id,
        }));
    }
    let columns = read_column_count(connection, &table, liveness).await?;
    let mut texts = Vec::new();
    for other in 0..columns {
        let text = match (i32::try_from(row), u32::try_from(other) == Ok(column)) {
            (Ok(row), false) => {
                let sibling = read_address(
                    connection,
                    &table,
                    TABLE_INTERFACE,
                    "GetAccessibleAt",
                    &(row, other),
                    liveness,
                )
                .await?;
                match sibling {
                    Some(sibling) => cell_text(connection, &sibling, liveness).await?,
                    None => String::new(),
                }
            }
            _ => String::new(),
        };
        texts.push(text);
    }
    let own_column = usize::try_from(column).unwrap_or(usize::MAX);
    Ok(
        first_row_text(own_column, texts.iter().map(String::as_str)).map(|row_text| CellPlace {
            row,
            column,
            row_text,
            table_id,
        }),
    )
}

/// What a node read learned about the grid it presents. `size` is the row and
/// column count of a node the platform reports as a table; `slots` describes
/// a child list that is only part of the node's children. A read that failed
/// leaves its fact unknown, never invented.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct GridRead {
    pub(crate) slots: Option<ChildSlots>,
    pub(crate) size: Option<(u32, u32)>,
    pub(crate) cell: Option<CellPlace>,
}

fn advertises(interfaces: &Field<Vec<String>>, name: &str) -> bool {
    interfaces.lists(name)
}

async fn read_property<T>(
    connection: &Connection,
    element: &AtspiElement,
    interface: &str,
    name: &str,
    liveness: Liveness,
) -> Result<Option<T>, AdapterError>
where
    T: TryFrom<OwnedValue>,
{
    Ok(field(
        property(connection, element, interface, name).await,
        liveness,
    )?
    .present()
    .and_then(|value| T::try_from(value.try_clone().ok()?).ok()))
}

fn unsigned(value: i32) -> Option<u32> {
    u32::try_from(value).ok()
}

async fn read_size(
    connection: &Connection,
    element: &AtspiElement,
    liveness: Liveness,
) -> Result<Option<(u32, u32)>, AdapterError> {
    let rows: Option<i32> =
        read_property(connection, element, TABLE_INTERFACE, "NRows", liveness).await?;
    let columns: Option<i32> =
        read_property(connection, element, TABLE_INTERFACE, "NColumns", liveness).await?;
    Ok(rows.and_then(unsigned).zip(columns.and_then(unsigned)))
}

/// The table size of one node, read only when the node advertises the `Table`
/// interface, and the place of one unnamed cell, read only when the node
/// advertises `TableCell` and has no name, so any other node costs no call.
pub(in crate::tree) async fn read_grid_facts(
    connection: &Connection,
    element: &AtspiElement,
    interfaces: &Field<Vec<String>>,
    unnamed: bool,
    liveness: Liveness,
) -> Result<GridRead, AdapterError> {
    let size = if advertises(interfaces, TABLE_INTERFACE) {
        read_size(connection, element, liveness).await?
    } else {
        None
    };
    let cell = if unnamed && is_table_cell(interfaces) {
        read_cell_place(connection, element, liveness).await?
    } else {
        None
    };
    Ok(GridRead {
        slots: None,
        size,
        cell,
    })
}

#[cfg(test)]
#[path = "cell_place_tests.rs"]
mod cell_place_tests;
