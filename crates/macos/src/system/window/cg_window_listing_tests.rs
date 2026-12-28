use super::*;
use core_foundation::{dictionary::CFDictionary, string::CFString};

#[test]
fn a_raised_app_window_is_listed_only_while_on_screen() {
    assert!(lists_window(0, true));
    assert!(lists_window(0, false));
    for raised in [3, 5, 8, 19] {
        assert!(lists_window(raised, true), "{raised}");
        assert!(!lists_window(raised, false), "{raised}");
    }
    for system in [-2147483624, -1, 20, 24, 25, 101, 2147483630] {
        assert!(!lists_window(system, true), "{system}");
    }
}

#[test]
fn a_dictionary_is_listed_by_the_layer_and_screen_rule_the_focus_join_shares() {
    use core_foundation::{base::TCFType, boolean::CFBoolean, number::CFNumber};

    let describe = |layer: i32, on_screen: bool| {
        CFDictionary::from_CFType_pairs(&[
            (
                CFString::new("kCGWindowLayer"),
                CFNumber::from(layer).as_CFType(),
            ),
            (
                CFString::new("kCGWindowIsOnscreen"),
                CFBoolean::from(on_screen).as_CFType(),
            ),
        ])
    };

    assert!(dictionary_is_listed(&describe(0, false)).unwrap());
    assert!(dictionary_is_listed(&describe(8, true)).unwrap());
    assert!(!dictionary_is_listed(&describe(8, false)).unwrap());
    assert!(!dictionary_is_listed(&describe(25, true)).unwrap());
    assert!(!dictionary_is_listed(&describe(101, true)).unwrap());
}
