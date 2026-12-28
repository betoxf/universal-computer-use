use super::*;

const ROWS: usize = 3;
const COLUMNS: usize = 2;

type Grid = Vec<Vec<usize>>;

fn text_of(cell: usize) -> String {
    format!("cell-{cell}")
}

fn address_token(row: usize, column: usize) -> String {
    format!("address-{row}-{column}")
}

fn base_grid() -> Grid {
    (0..ROWS)
        .map(|row| (0..COLUMNS).map(|column| row * COLUMNS + column).collect())
        .collect()
}

fn permutations(items: Vec<usize>) -> Vec<Vec<usize>> {
    if items.len() <= 1 {
        return vec![items];
    }
    let mut all = Vec::new();
    for index in 0..items.len() {
        let mut rest = items.clone();
        let head = rest.remove(index);
        for mut tail in permutations(rest) {
            tail.insert(0, head);
            all.push(tail);
        }
    }
    all
}

fn mutations() -> Vec<Grid> {
    let base = base_grid();
    let mut grids = vec![base.clone()];
    for deleted in 0..ROWS {
        let mut grid = base.clone();
        grid.remove(deleted);
        grids.push(grid);
    }
    for at in 0..=ROWS {
        let mut grid = base.clone();
        grid.insert(at, vec![100 + at * 2, 101 + at * 2]);
        grids.push(grid);
    }
    for order in permutations((0..ROWS).collect()) {
        grids.push(order.iter().map(|row| base[*row].clone()).collect());
    }
    for deleted in 0..COLUMNS {
        grids.push(
            base.iter()
                .map(|row| {
                    let mut row = row.clone();
                    row.remove(deleted);
                    row
                })
                .collect(),
        );
    }
    for at in 0..=COLUMNS {
        grids.push(
            base.iter()
                .enumerate()
                .map(|(index, row)| {
                    let mut row = row.clone();
                    row.insert(at, 200 + index * 3 + at);
                    row
                })
                .collect(),
        );
    }
    for order in permutations((0..COLUMNS).collect()) {
        grids.push(
            base.iter()
                .map(|row| order.iter().map(|column| row[*column]).collect())
                .collect(),
        );
    }
    grids
}

fn captured_cell(row: usize, column: usize) -> RefEntry {
    let mut entry = entry();
    entry.identity.role = "cell".into();
    entry.identity.retained_object = Some(tagged_element_token(&address_token(row, column)));
    entry.identity.native_id = Some(crate::ElementIdentifier::grid_cell(
        row as u32,
        column as u32,
    ));
    entry.identity.name = recorded_name(
        Some(text_of(base_grid()[row][column])),
        true,
        entry.identity.native_id.as_ref(),
    );
    entry
}

fn live_match(entry: &RefEntry, row: usize, column: usize, cell: usize) -> IdentityMatch {
    let identifiers = IdentifierEvidence::typed(
        [crate::ElementIdentifier::grid_cell(
            row as u32,
            column as u32,
        )],
        Some(0),
        true,
    )
    .with_element_token(&address_token(row, column));
    identity_match(
        entry,
        &LocatorField::Known(text_of(cell)),
        &LocatorField::Absent,
        &LocatorField::Absent,
        &identifiers,
    )
}

#[test]
fn a_cell_ref_never_matches_a_different_cell_after_rows_or_columns_change() {
    let mut cases = 0;
    let mut matched_after_change = 0;
    for grid in mutations() {
        for row in 0..ROWS {
            for column in 0..COLUMNS {
                let entry = captured_cell(row, column);
                let captured = base_grid()[row][column];
                if let Some(live) = grid.get(row).and_then(|cells| cells.get(column)) {
                    cases += 1;
                    let verdict = live_match(&entry, row, column, *live);
                    assert_eq!(
                        verdict == IdentityMatch::Match,
                        *live == captured,
                        "address ({row},{column}) now holds cell {live}, captured cell {captured}, grid {grid:?}"
                    );
                    if *live == captured {
                        matched_after_change += 1;
                    }
                }
            }
        }
    }
    assert_eq!(cases, 114);
    assert!(matched_after_change >= ROWS * COLUMNS);
}

#[test]
fn a_borrowed_name_is_kept_beside_a_grid_position_and_dropped_beside_an_identifier() {
    let grid = crate::ElementIdentifier::grid_cell(0, 0);
    let named = crate::ElementIdentifier {
        kind: crate::IdentifierKind::AxIdentifier,
        value: "save".into(),
    };
    assert_eq!(
        recorded_name(Some("beta".into()), true, Some(&grid)),
        Some("beta".into())
    );
    assert_eq!(recorded_name(Some("beta".into()), true, Some(&named)), None);
}

#[test]
fn a_blank_cell_ref_never_matches_a_cell_whose_text_moved_in() {
    let mut blank = entry();
    blank.identity.role = "cell".into();
    blank.identity.retained_object = Some(tagged_element_token(&address_token(1, 0)));
    blank.identity.native_id = Some(crate::ElementIdentifier::grid_cell(1, 0));
    let identifiers =
        IdentifierEvidence::typed([crate::ElementIdentifier::grid_cell(1, 0)], Some(0), true)
            .with_element_token(&address_token(1, 0));

    assert_eq!(
        identity_match(
            &blank,
            &LocatorField::Absent,
            &LocatorField::Absent,
            &LocatorField::Absent,
            &identifiers,
        ),
        IdentityMatch::Match
    );
    assert_eq!(
        identity_match(
            &blank,
            &LocatorField::Known("  ".into()),
            &LocatorField::Absent,
            &LocatorField::Absent,
            &identifiers,
        ),
        IdentityMatch::Match
    );
    assert_eq!(
        identity_match(
            &blank,
            &LocatorField::Known("moved-in".into()),
            &LocatorField::Absent,
            &LocatorField::Absent,
            &identifiers,
        ),
        IdentityMatch::NoMatch
    );
    assert_eq!(
        identity_match(
            &blank,
            &LocatorField::Absent,
            &LocatorField::Known("42".into()),
            &LocatorField::Absent,
            &identifiers,
        ),
        IdentityMatch::NoMatch
    );
    assert_eq!(
        identity_match(
            &blank,
            &LocatorField::Unknown,
            &LocatorField::Absent,
            &LocatorField::Absent,
            &identifiers,
        ),
        IdentityMatch::Unknown
    );
}

struct LiveCellAdapter {
    live_name: Option<String>,
}

impl crate::adapter::ObservationOps for LiveCellAdapter {
    fn resolve_element_strict(
        &self,
        _entry: &RefEntry,
        _deadline: crate::Deadline,
    ) -> Result<crate::NativeHandle, crate::AdapterError> {
        Ok(crate::NativeHandle::null())
    }

    fn get_live_element(
        &self,
        _handle: &crate::NativeHandle,
        _deadline: crate::Deadline,
    ) -> Result<crate::LiveElement, crate::AdapterError> {
        let identifiers =
            IdentifierEvidence::typed([crate::ElementIdentifier::grid_cell(0, 0)], Some(0), true)
                .with_element_token(&address_token(0, 0));
        Ok(crate::LiveElement {
            identity: crate::LiveIdentity {
                name: self
                    .live_name
                    .clone()
                    .map(LocatorField::Known)
                    .unwrap_or(LocatorField::Absent),
                description: LocatorField::Absent,
                identifiers,
            },
            state: crate::ElementState {
                role: "cell".into(),
                states: Vec::new(),
                value: None,
                enabled: Some(true),
                hidden: Some(false),
                offscreen: Some(false),
            },
            states_complete: true,
            bounds: None,
            available_actions: Vec::new(),
        })
    }
}

impl crate::adapter::ActionOps for LiveCellAdapter {}
impl crate::adapter::InputOps for LiveCellAdapter {}
impl crate::adapter::SystemOps for LiveCellAdapter {}

#[test]
fn resolve_saved_ref_refuses_a_grid_cell_token_when_other_text_moved_into_its_address() {
    let deadline = crate::Deadline::after(5_000).unwrap();
    let cell = captured_cell(0, 0);

    let matching = LiveCellAdapter {
        live_name: Some(text_of(0)),
    };
    assert!(
        crate::refs::resolve_saved_ref::resolve_saved_ref(&matching, &cell, deadline, None).is_ok()
    );

    let shifted = LiveCellAdapter {
        live_name: Some(text_of(2)),
    };
    let error = crate::refs::resolve_saved_ref::resolve_saved_ref(&shifted, &cell, deadline, None)
        .err()
        .expect("shifted grid cell must be refused");
    assert_eq!(error.code, crate::ErrorCode::StaleRef);
}
