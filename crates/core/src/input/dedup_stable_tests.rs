use super::dedup_stable;

#[test]
fn keeps_the_first_of_each_item_in_order() {
    assert_eq!(dedup_stable([3, 1, 3, 2, 1]), vec![3, 1, 2]);
    assert_eq!(dedup_stable(Vec::<u8>::new()), Vec::<u8>::new());
}
