use agent_desktop_core::{ElementIdentifier, IdentifierKind, LocatorField};

use super::resolve_vocabulary;
use crate::tree::LabelOutcome;
use crate::tree::properties::cell_place::CellPlace;
use crate::tree::test_support::helpers::read_of;
use crate::tree::vocabulary::role_numbers::{PANEL, TABLE, TABLE_CELL};

const ROWS: usize = 3;
const COLUMNS: usize = 2;

#[test]
fn a_table_carries_its_row_and_column_counts() {
    let mut read = read_of(TABLE, "", &[]);
    read.node.properties.grid.size = Some((1_048_576, 16_384));
    let vocabulary = resolve_vocabulary(&read.node, &LabelOutcome::Failed, false, false);
    assert_eq!(vocabulary.descriptor.row_count, Some(1_048_576));
    assert_eq!(vocabulary.descriptor.column_count, Some(16_384));
}

#[test]
fn a_node_without_table_size_is_unchanged() {
    let read = read_of(PANEL, "", &[]);
    let vocabulary = resolve_vocabulary(&read.node, &LabelOutcome::Failed, false, false);
    assert!(vocabulary.identifiers.identifiers().is_empty());
    assert_eq!(vocabulary.descriptor.row_count, None);
    assert_eq!(vocabulary.descriptor.column_count, None);
}

fn cell_vocabulary(place: Option<CellPlace>) -> super::ResolvedVocabulary {
    let mut read = read_of(TABLE_CELL, "", &[]);
    read.node.properties.grid.cell = place;
    resolve_vocabulary(&read.node, &LabelOutcome::Unlabelled, false, false)
}

fn place(row: usize, column: usize, text: &str) -> Option<CellPlace> {
    Some(CellPlace {
        row: row as u32,
        column: column as u32,
        row_text: text.to_owned(),
        table_id: String::new(),
    })
}

#[test]
fn an_unnamed_cell_takes_its_row_text_as_a_borrowed_name_beside_its_grid_position() {
    let vocabulary = cell_vocabulary(place(2, 1, "Modelines"));
    assert_eq!(vocabulary.name, LocatorField::Known("Modelines".to_owned()));
    assert!(vocabulary.identifiers.name_is_borrowed());
    assert_eq!(
        vocabulary.identifiers.preferred_identifier(),
        Some(&ElementIdentifier::grid_cell(2, 1))
    );
    assert_eq!(
        vocabulary
            .identifiers
            .preferred_identifier()
            .map(|id| id.kind),
        Some(IdentifierKind::GridCell)
    );
}

#[test]
fn an_unnamed_cell_without_a_place_stays_unnamed_and_unidentified() {
    let vocabulary = cell_vocabulary(None);
    assert_eq!(vocabulary.name, LocatorField::Absent);
    assert!(vocabulary.identifiers.identifiers().is_empty());
}

fn identity_of(row: usize, column: usize, rows: &[usize]) -> (LocatorField<String>, String) {
    let text = format!("plugin-{}", rows[row]);
    let vocabulary = cell_vocabulary(place(row, column, &text));
    let id = vocabulary
        .identifiers
        .preferred_identifier()
        .map(|id| id.value.clone())
        .unwrap_or_default();
    (vocabulary.name, id)
}

fn orders(items: Vec<usize>) -> Vec<Vec<usize>> {
    if items.len() <= 1 {
        return vec![items];
    }
    let mut all = Vec::new();
    for index in 0..items.len() {
        let mut rest = items.clone();
        let head = rest.remove(index);
        for mut tail in orders(rest) {
            tail.insert(0, head);
            all.push(tail);
        }
    }
    all
}

#[test]
fn a_cell_identity_names_one_cell_and_a_moved_row_never_matches_another_row() {
    let base: Vec<usize> = (0..ROWS).collect();
    let mut compared = 0;
    for live_rows in orders(base.clone()) {
        for row in 0..ROWS {
            for column in 0..COLUMNS {
                let captured = identity_of(row, column, &base);
                for live_row in 0..ROWS {
                    for live_column in 0..COLUMNS {
                        let live = identity_of(live_row, live_column, &live_rows);
                        compared += 1;
                        let same_cell = live_rows[live_row] == base[row] && live_column == column;
                        assert_eq!(
                            live == captured,
                            same_cell && live_row == row,
                            "captured ({row},{column}), live ({live_row},{live_column}) holding row {}, order {live_rows:?}",
                            live_rows[live_row]
                        );
                    }
                }
            }
        }
    }
    assert_eq!(compared, 6 * ROWS * COLUMNS * ROWS * COLUMNS);
}

fn cell_with_ids(cell_id: &str, table_id: &str) -> super::ResolvedVocabulary {
    let mut read = read_of(TABLE_CELL, "", &[]);
    read.node.properties.accessible_id = crate::tree::Field::Present(cell_id.to_owned());
    read.node.properties.grid.cell = Some(CellPlace {
        row: 1,
        column: 0,
        row_text: "Welcome".to_owned(),
        table_id: table_id.to_owned(),
    });
    resolve_vocabulary(&read.node, &LabelOutcome::Unlabelled, false, false)
}

#[test]
fn a_cell_that_repeats_its_tables_id_is_identified_by_its_position() {
    let vocabulary = cell_with_ids(
        "QApplication.Window.FileTree",
        "QApplication.Window.FileTree",
    );
    assert_eq!(
        vocabulary.identifiers.preferred_identifier(),
        Some(&ElementIdentifier::grid_cell(1, 0))
    );
}

#[test]
fn a_cell_with_its_own_id_keeps_it() {
    let vocabulary = cell_with_ids(
        "QApplication.Window.FileTree.rowOne",
        "QApplication.Window.FileTree",
    );
    assert_eq!(
        vocabulary
            .identifiers
            .preferred_identifier()
            .map(|id| id.value.as_str()),
        Some("QApplication.Window.FileTree.rowOne")
    );
}
