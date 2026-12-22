use super::{first_row_text, single_index};

#[test]
fn a_span_of_one_gives_the_index_and_any_other_span_gives_none() {
    assert_eq!(single_index(4, 1), Some(4));
    assert_eq!(single_index(4, 0), None);
    assert_eq!(single_index(4, 2), None);
    assert_eq!(single_index(-1, 1), None);
}

#[test]
fn the_row_text_is_the_first_text_of_another_cell_in_column_order() {
    assert_eq!(first_row_text(0, ["", "alpha"]), Some("alpha".to_owned()));
    assert_eq!(first_row_text(1, ["x", "alpha"]), Some("x".to_owned()));
    assert_eq!(first_row_text(0, ["own", "  "]), None);
    assert_eq!(first_row_text(0, []), None);
}
