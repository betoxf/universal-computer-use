use super::*;

#[test]
fn a_rich_edit_read_loses_only_its_single_trailing_mark() {
    for (value, rich_edit, expected) in [
        ("abc\r", true, "abc"),
        ("abc", true, "abc"),
        ("abc\r", false, "abc\r"),
        ("\r", true, ""),
        ("\r\n", true, "\r\n"),
    ] {
        assert_eq!(
            strip_rich_edit_mark(value.to_owned(), rich_edit),
            expected,
            "value={value:?} rich_edit={rich_edit}"
        );
    }
}

#[test]
fn the_echo_bound_counts_utf16_units_not_bytes_or_scalars() {
    let limit = MAX_ECHO_FIELD_UTF16;
    assert!(within_limit(&"a".repeat(limit), limit));
    assert!(!within_limit(&"a".repeat(limit + 1), limit));
    assert!(within_limit(&"😀".repeat(limit / 2), limit));
    assert!(!within_limit(&"😀".repeat(limit / 2 + 1), limit));
}

#[test]
fn the_read_cap_is_one_past_the_bound_and_never_overflows() {
    assert_eq!(
        read_cap(MAX_ECHO_FIELD_UTF16),
        MAX_ECHO_FIELD_UTF16 as i32 + 1
    );
    assert_eq!(read_cap(usize::MAX), i32::MAX);
}

#[test]
fn selection_range_rejects_oversize_or_out_of_bounds_ranges() {
    assert_eq!(selection_range("a😀", "bc", "a😀bc!", 16), Some(3..5));
    assert_eq!(selection_range("a", "bcd", "ab", 16), None);
    assert_eq!(selection_range("a", "12345", "a12345", 4), None);
}
