use super::selection_of_shown_row;

#[test]
fn an_unselected_reading_counts_only_on_a_row_that_is_shown() {
    let readings = [None, Some(false), Some(true)];
    for selected in readings {
        for showing in readings {
            let expected = match (selected, showing) {
                (Some(true), _) => Some(true),
                (Some(false), Some(true)) => Some(false),
                _ => None,
            };
            assert_eq!(selection_of_shown_row(selected, showing), expected);
        }
    }
    assert_eq!(selection_of_shown_row(Some(false), Some(false)), None);
    assert_eq!(selection_of_shown_row(Some(false), None), None);
}
