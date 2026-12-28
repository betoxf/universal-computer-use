use super::*;
use crate::refs::ref_alloc::allocate_refs;
use crate::refs::ref_alloc_config::RefAllocConfig;
use crate::{AccessibilityNode, ElementIdentifier, IdentifierKind, RefMap};

fn row(name: &str, id: &str) -> AccessibilityNode {
    AccessibilityNode {
        ref_id: None,
        role: "option".into(),
        identity: crate::NodeIdentity {
            name: Some(name.into()),
            native_id: Some(ElementIdentifier {
                kind: IdentifierKind::AutomationId,
                value: id.into(),
            }),
            ..Default::default()
        },
        presentation: Default::default(),
        children_count: None,
        subtree_truncated: false,
        children: vec![],
    }
}

fn captured_native_ids(rows: Vec<AccessibilityNode>) -> Vec<Option<String>> {
    let mut root = row("list", "list");
    root.role = "window".into();
    root.children = rows;
    let mut refmap = RefMap::new();
    let config = RefAllocConfig {
        capture: None,
        options: Default::default(),
        source: crate::refs::ref_alloc_config::RefAllocSource {
            pid: crate::ProcessId::new(1),
            app: None,
            window_id: None,
            window_title: None,
            window_bounds_hash: None,
            process_instance: Some("test-instance"),
            surface: crate::adapter::SnapshotSurface::Window,
        },
        scope: crate::refs::ref_alloc_config::RefAllocScope {
            root_ref_id: None,
            path_prefix: &[],
        },
    };
    let out = allocate_refs(root, &mut refmap, &config).unwrap();
    out.children
        .iter()
        .map(|child| {
            let entry = refmap.get(child.ref_id.as_deref().unwrap()).unwrap();
            entry.identity.native_id.as_ref().map(|id| id.value.clone())
        })
        .collect()
}

#[test]
fn row_index_ids_are_not_recorded_as_identity() {
    let recorded = captured_native_ids(vec![row("a", "0"), row("b", "1"), row("c", "2")]);
    assert_eq!(recorded, [None, None, None]);
}

#[test]
fn ids_that_are_not_an_ordinal_run_stay_identity() {
    let recorded = captured_native_ids(vec![row("a", "104"), row("b", "103"), row("c", "119")]);
    assert_eq!(
        recorded,
        [Some("104".into()), Some("103".into()), Some("119".into())]
    );
}

#[test]
fn run_detection_is_per_role_and_canonical_decimal_only() {
    let flags = positional_flags(&[
        ("option", Some("0")),
        ("group", Some("1")),
        ("option", Some("1")),
        ("row", Some("007")),
        ("row", Some("008")),
        ("tab", Some("OkButton")),
        ("tab", Some("OkButton2")),
    ]);
    assert_eq!(flags, [true, false, true, false, false, false, false]);
}

#[test]
fn control_ids_that_are_consecutive_but_not_the_ordinal_stay_identity() {
    let toolbar = [
        ("button", Some("101")),
        ("button", Some("102")),
        ("button", Some("103")),
    ];
    assert_eq!(positional_flags(&toolbar), [false, false, false]);
    let dialog = [("button", Some("1")), ("button", Some("2"))];
    assert_eq!(positional_flags(&dialog), [false, false]);
}

#[test]
fn items_with_consecutive_ids_that_skip_their_ordinal_stay_identity() {
    let items = [
        ("option", Some("5")),
        ("option", Some("6")),
        ("option", Some("7")),
    ];
    assert_eq!(positional_flags(&items), [false, false, false]);
    let mixed = [
        ("option", Some("0")),
        ("option", Some("2")),
        ("option", Some("1")),
    ];
    assert_eq!(positional_flags(&mixed), [false, false, false]);
}

#[test]
fn collection_items_whose_ids_equal_their_ordinal_are_positional_zero_or_one_based() {
    for role in ["option", "treeitem", "row", "cell"] {
        let zero = [(role, Some("0")), (role, Some("1")), (role, Some("2"))];
        assert_eq!(positional_flags(&zero), [true, true, true], "{role}");
        let one = [(role, Some("1")), (role, Some("2"))];
        assert_eq!(positional_flags(&one), [true, true], "{role}");
    }
}

#[test]
fn ids_equal_to_the_ordinal_on_non_collection_roles_stay_identity() {
    for role in ["button", "checkbox", "textfield", "tab", "menuitem"] {
        let siblings = [(role, Some("0")), (role, Some("1")), (role, Some("2"))];
        assert_eq!(positional_flags(&siblings), [false, false, false], "{role}");
    }
}

#[test]
fn a_lone_numeric_id_stays_identity() {
    assert_eq!(positional_flags(&[("option", Some("5"))]), [false]);
}

/// Property: a ref captured as unique resolves to the element it was captured
/// from or to nothing, never to another element. Enumerated over every
/// permutation of 4 rows, every twin/unique name layout over a 2-letter
/// alphabet, ids equal to the row index, and every one-row rename.
#[test]
fn a_unique_ref_never_resolves_to_another_row() {
    let layouts: Vec<[&str; 4]> = (0..16)
        .map(|bits| std::array::from_fn(|i| if bits >> i & 1 == 1 { "x" } else { "y" }))
        .chain([
            ["a", "b", "c", "d"],
            ["a", "a", "b", "c"],
            ["a", "b", "a", "b"],
        ])
        .collect();
    let mut checked = 0u32;
    for layout in &layouts {
        for order in permutations(4) {
            let captured: Vec<(usize, String)> = (0..4)
                .map(|pos| (order[pos], layout[order[pos]].to_string()))
                .collect();
            let recorded = captured_native_ids(
                captured
                    .iter()
                    .enumerate()
                    .map(|(pos, (_, name))| row(name, &pos.to_string()))
                    .collect(),
            );
            for later_order in permutations(4) {
                for rename in 0..=4usize {
                    let live: Vec<(usize, String)> = (0..4)
                        .map(|pos| {
                            let element = later_order[pos];
                            let name = if rename < 4 && element == rename {
                                "renamed".to_string()
                            } else {
                                layout[element].to_string()
                            };
                            (element, name)
                        })
                        .collect();
                    for (pos, (element, name)) in captured.iter().enumerate() {
                        let multiplicity = captured
                            .iter()
                            .enumerate()
                            .filter(|(other_pos, (_, other))| {
                                other == name && recorded[*other_pos] == recorded[pos]
                            })
                            .count();
                        if multiplicity != 1 {
                            continue;
                        }
                        let matches: Vec<usize> = live
                            .iter()
                            .enumerate()
                            .filter(|(live_pos, (_, live_name))| {
                                let id_ok = recorded[pos]
                                    .as_deref()
                                    .is_none_or(|id| id == live_pos.to_string());
                                id_ok && live_name == name
                            })
                            .map(|(_, (live_element, _))| *live_element)
                            .collect();
                        assert!(
                            matches.iter().all(|found| found == element),
                            "layout {layout:?} captured {order:?} live {later_order:?} rename {rename}: ref for element {element} matched {matches:?}"
                        );
                        checked += 1;
                    }
                }
            }
        }
    }
    assert_eq!(checked, 40_320);
}

fn permutations(n: usize) -> Vec<Vec<usize>> {
    if n == 0 {
        return vec![vec![]];
    }
    let mut all = Vec::new();
    for smaller in permutations(n - 1) {
        for at in 0..=smaller.len() {
            let mut next = smaller.clone();
            next.insert(at, n - 1);
            all.push(next);
        }
    }
    all
}
