use super::*;

fn link(role: &str, subrole: Option<&str>, visible: Option<bool>) -> Link {
    Link {
        role: Some(role.into()),
        subrole: subrole.map(Into::into),
        visible,
    }
}

#[test]
fn a_menu_item_in_a_plain_group_marks_a_popup() {
    let chain = [link("AXGroup", None, None), link("AXWebArea", None, None)];
    assert!(holds_popup(&chain));
}

#[test]
fn a_menu_item_below_a_menu_part_marks_no_popup() {
    for role in MENU_PARTS {
        assert!(!holds_popup(&[link(role, None, None)]), "{role}");
    }
}

#[test]
fn a_landmark_or_hidden_ancestor_marks_no_popup() {
    assert!(!holds_popup(&[
        link("AXGroup", None, None),
        link("AXGroup", Some("AXLandmarkNavigation"), None),
    ]));
    assert!(!holds_popup(&[
        link("AXGroup", None, None),
        link("AXGroup", None, Some(false)),
    ]));
}

#[test]
fn an_empty_parent_chain_marks_no_popup() {
    assert!(!holds_popup(&[]));
}

#[test]
fn a_hidden_item_does_not_poison_a_visible_sibling() {
    let mut cache: PopupCache<&str> = PopupCache {
        settled: false,
        last: None,
    };
    let judge = |visible, cache: &mut PopupCache<&str>| {
        judge_item(
            cache,
            visible,
            || Ok(Some("popup")),
            |a, b| a == b,
            |_| {
                Ok(vec![
                    link("AXGroup", None, None),
                    link("AXWebArea", None, None),
                ])
            },
        )
    };
    assert_eq!(judge(Some(false), &mut cache).ok(), Some(false));
    assert_eq!(cache.last, None);
    assert_eq!(judge(Some(true), &mut cache).ok(), Some(true));
    assert_eq!(cache.last, Some(("popup", true)));
    assert!(cache.settled);
}
