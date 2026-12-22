use super::*;

#[test]
fn only_failure_escalates_and_the_singular_read_is_last() {
    let codes = (-25215..=-25199).chain([0, 1, i32::MIN]);
    for code in codes {
        for rung in [ArrayRung::Count, ArrayRung::Paged, ArrayRung::Singular] {
            let expected =
                (code == -25200 && rung != ArrayRung::Singular).then_some(ArrayRung::Singular);
            assert_eq!(escalate(rung, code), expected, "{rung:?} {code}");
        }
    }
}

#[test]
fn a_page_of_a_whole_array_is_clamped_to_its_bounds() {
    for len in 0..6 {
        for index in 0..8 {
            for max in 0..8 {
                let range = page_range(len, index, max);
                assert!(
                    range.end <= len && range.len() <= max,
                    "{len} {index} {max}"
                );
                let expected = (index..index.saturating_add(max)).filter(|i| *i < len);
                assert!(range.eq(expected), "{len} {index} {max}");
            }
        }
    }
}
