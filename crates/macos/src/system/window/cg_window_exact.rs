use agent_desktop_core::{AdapterError, Deadline};
use core_foundation::array::CFArray;

use super::cg_window::{WindowDictionary, WindowRecord, WindowRecordScope};

pub(crate) fn exact_window_record_until(
    window_number: i64,
    deadline: Deadline,
) -> Result<Option<WindowRecord>, AdapterError> {
    super::cg_window::ensure_before_deadline(deadline)?;
    let dictionaries = exact_window_dictionaries(window_number)?;
    let mut records = super::cg_window::records_from_dictionaries(
        dictionaries.clone(),
        WindowRecordScope::Window(window_number),
    )?;
    super::cg_window_owner::capture_process_instances(
        &mut records,
        deadline,
        WindowRecordScope::Window(window_number),
    )?;
    let listed = validate_exact_record(window_number, records)?;
    if listed.is_some() {
        super::cg_window::ensure_before_deadline(deadline)?;
        return Ok(listed);
    }
    unlisted_surface_window_record(window_number, &dictionaries, deadline, |pid, number| {
        crate::tree::surface_window::find_surface_with_number(pid, number, None, deadline)
            .map(|found| found.is_some())
    })
}

fn validate_exact_record(
    window_number: i64,
    mut records: Vec<WindowRecord>,
) -> Result<Option<WindowRecord>, AdapterError> {
    if records.len() > 1 {
        return Err(exact_window_source_error(
            "CoreGraphics returned multiple records for one exact window ID",
            window_number,
        ));
    }
    let record = records.pop();
    if record
        .as_ref()
        .is_some_and(|record| record.window_number != window_number)
    {
        return Err(exact_window_source_error(
            "CoreGraphics returned a different record for one exact window ID",
            window_number,
        ));
    }
    Ok(record)
}

/// A surface window an application shows above the Dock level: the inventory
/// leaves it out, but it is a real window a caller can name.
fn unlisted_surface_window_record(
    window_number: i64,
    dictionaries: &[WindowDictionary],
    deadline: Deadline,
    mut surface_backed: impl FnMut(i32, i64) -> Result<bool, AdapterError>,
) -> Result<Option<WindowRecord>, AdapterError> {
    for dictionary in dictionaries {
        let layer = super::cg_window::required_int_field(dictionary, "kCGWindowLayer")?;
        let visible = super::cg_window::bool_field(dictionary, "kCGWindowIsOnscreen")?;
        if !visible || layer < 0 {
            continue;
        }
        let Some(record) = super::cg_window::record_from_dictionary(
            dictionary,
            WindowRecordScope::Window(window_number),
            visible,
        )?
        else {
            continue;
        };
        if !surface_backed(record.pid, window_number)? {
            continue;
        }
        let mut records = vec![record];
        super::cg_window_owner::capture_process_instances(
            &mut records,
            deadline,
            WindowRecordScope::Window(window_number),
        )?;
        super::cg_window::ensure_before_deadline(deadline)?;
        return Ok(records.pop());
    }
    super::cg_window::ensure_before_deadline(deadline)?;
    Ok(None)
}

/// Whether the inventory lists the window, or `None` when it no longer exists.
/// A focused window the inventory does not list, such as the panel of a system
/// prompt on a layer above the Dock, can never join to an inventory record.
pub(crate) fn window_is_listed(window_number: i64) -> Result<Option<bool>, AdapterError> {
    exact_window_dictionaries(window_number)?
        .first()
        .map(super::cg_window_listing::dictionary_is_listed)
        .transpose()
}

fn exact_window_dictionaries(window_number: i64) -> Result<Vec<WindowDictionary>, AdapterError> {
    let window_id = u32::try_from(window_number).map_err(|_| {
        exact_window_source_error("Window ID is outside the CoreGraphics range", window_number)
    })?;
    let requested = CFArray::from_copyable(&[window_id]);
    let descriptions =
        core_graphics::window::create_description_from_array(requested).ok_or_else(|| {
            exact_window_source_error(
                "CGWindowListCreateDescriptionFromArray returned null",
                window_number,
            )
        })?;
    Ok(descriptions.iter().map(|record| record.clone()).collect())
}

fn exact_window_source_error(message: &str, window_number: i64) -> AdapterError {
    super::cg_window::inventory_error(message).with_details(serde_json::json!({
        "kind": "exact_window_inventory_source",
        "source": "core_graphics_exact_window",
        "window_id": format!("w-{window_number}"),
        "complete": false,
        "retryable": true,
    }))
}

#[cfg(test)]
#[path = "cg_window_exact_tests.rs"]
mod tests;
