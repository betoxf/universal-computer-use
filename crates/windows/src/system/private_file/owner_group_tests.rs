//! Which token groups may own a file created by the same human.

use crate::system::private_file::owner::group_can_own;

const SE_GROUP_MANDATORY: u32 = 0x1;
const SE_GROUP_ENABLED_BY_DEFAULT: u32 = 0x2;
const SE_GROUP_ENABLED: u32 = 0x4;
const SE_GROUP_OWNER: u32 = 0x8;
const SE_GROUP_USE_FOR_DENY_ONLY: u32 = 0x10;

const DEFINING_BITS: [u32; 5] = [
    SE_GROUP_MANDATORY,
    SE_GROUP_ENABLED_BY_DEFAULT,
    SE_GROUP_ENABLED,
    SE_GROUP_OWNER,
    SE_GROUP_USE_FOR_DENY_ONLY,
];

fn every_attribute_combination() -> impl Iterator<Item = u32> {
    (0..1_u32 << DEFINING_BITS.len()).map(|mask| {
        DEFINING_BITS
            .iter()
            .enumerate()
            .filter(|(index, _)| mask & (1 << index) != 0)
            .fold(0, |attributes, (_, bit)| attributes | bit)
    })
}

#[test]
fn only_a_deny_only_administrators_group_owns_without_the_owner_flag() {
    for attributes in every_attribute_combination() {
        for is_administrators in [false, true] {
            let expected = attributes & SE_GROUP_OWNER != 0
                || (attributes & SE_GROUP_USE_FOR_DENY_ONLY != 0 && is_administrators);
            assert_eq!(
                group_can_own(attributes, is_administrators),
                expected,
                "attributes {attributes:#x}, administrators {is_administrators}"
            );
        }
    }
}

#[test]
fn a_deny_only_group_other_than_administrators_never_owns() {
    assert!(!group_can_own(SE_GROUP_USE_FOR_DENY_ONLY, false));
    assert!(!group_can_own(
        SE_GROUP_USE_FOR_DENY_ONLY | SE_GROUP_ENABLED,
        false
    ));
}

#[test]
fn an_enabled_administrators_group_without_the_owner_flag_does_not_own() {
    assert!(!group_can_own(SE_GROUP_ENABLED | SE_GROUP_MANDATORY, true));
}
