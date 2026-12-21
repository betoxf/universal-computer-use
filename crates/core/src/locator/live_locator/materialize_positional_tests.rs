use super::materialize::materialize_refmap;
use super::test_support::{evidence, node, tree};
use super::{IdentifierEvidence, LocatorEvidence};
use crate::locator::LocatorQuery;
use crate::{ElementIdentifier, IdentifierKind};

fn row(name: &str, id: &str) -> LocatorEvidence {
    let mut row = evidence("option", Some(name));
    row.identifiers = IdentifierEvidence::typed(
        [ElementIdentifier {
            kind: IdentifierKind::AutomationId,
            value: id.into(),
        }],
        Some(0),
        true,
    );
    row
}

fn published_native_ids(rows: Vec<LocatorEvidence>) -> Vec<Option<String>> {
    let count = rows.len();
    let mut nodes = vec![node(
        0,
        evidence("list", Some("Files")),
        (1..=count as u32).collect(),
        &[],
    )];
    for (position, row) in rows.into_iter().enumerate() {
        nodes.push(node(position as u32 + 1, row, vec![], &[position]));
    }
    let mut observed = tree(nodes, vec![0], true);
    let (refmap, _) = materialize_refmap(&mut observed, &LocatorQuery::default(), None).unwrap();
    observed.nodes[1..]
        .iter()
        .map(|row| {
            let entry = refmap.get(row.ref_id.as_deref().unwrap()).unwrap();
            entry.identity.native_id.as_ref().map(|id| id.value.clone())
        })
        .collect()
}

#[test]
fn a_found_row_does_not_record_its_row_index_as_identity() {
    let recorded = published_native_ids(vec![row("same", "0"), row("same", "1"), row("zeta", "2")]);
    assert_eq!(recorded, [None, None, None]);
}

#[test]
fn a_found_row_keeps_an_id_that_is_not_an_ordinal_run() {
    let recorded = published_native_ids(vec![row("a", "OkButton"), row("b", "CancelButton")]);
    assert_eq!(
        recorded,
        [Some("OkButton".into()), Some("CancelButton".into())]
    );
}

struct PositionalRowAdapter {
    window_reads: std::sync::atomic::AtomicUsize,
    nested_buttons: bool,
}

impl PositionalRowAdapter {
    fn row_evidence(name: &str, id: &str, y: f64, include_name: bool) -> LocatorEvidence {
        let mut item = evidence("option", include_name.then_some(name));
        if !include_name {
            item.name = super::LocatorField::Unknown;
            item.value = super::LocatorField::Unknown;
        }
        item.identifiers = IdentifierEvidence::typed(
            [ElementIdentifier {
                kind: IdentifierKind::AutomationId,
                value: id.into(),
            }],
            Some(0),
            true,
        );
        item.ref_evidence.bounds = super::LocatorField::Known(crate::Rect {
            x: 10.0,
            y,
            width: 120.0,
            height: 24.0,
        });
        item
    }

    fn button_evidence(y: f64, include_name: bool) -> LocatorEvidence {
        let mut item = evidence("button", include_name.then_some("Open"));
        if !include_name {
            item.name = super::LocatorField::Unknown;
            item.value = super::LocatorField::Unknown;
        }
        item.ref_evidence.bounds = super::LocatorField::Known(crate::Rect {
            x: 20.0,
            y,
            width: 60.0,
            height: 20.0,
        });
        item
    }
}

impl crate::adapter::ObservationOps for PositionalRowAdapter {
    fn observe_tree(
        &self,
        root: super::ObservationRoot<'_>,
        request: &super::ObservationRequest,
    ) -> Result<super::ObservedTree, crate::AdapterError> {
        let read_names = request.evidence_for_raw_depth(0).name;
        match root {
            super::ObservationRoot::Window(_) => {
                self.window_reads
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut list = evidence("list", read_names.then_some("Files"));
                if !read_names {
                    list.name = super::LocatorField::Unknown;
                }
                let nodes = if self.nested_buttons {
                    vec![
                        node(0, list, vec![1, 3], &[]),
                        node(
                            1,
                            Self::row_evidence("Alpha", "0", 10.0, read_names),
                            vec![2],
                            &[0],
                        ),
                        node(2, Self::button_evidence(12.0, read_names), vec![], &[0, 0]),
                        node(
                            3,
                            Self::row_evidence("Beta", "1", 40.0, read_names),
                            vec![4],
                            &[1],
                        ),
                        node(4, Self::button_evidence(42.0, read_names), vec![], &[1, 0]),
                    ]
                } else {
                    vec![
                        node(0, list, vec![1, 2, 3], &[]),
                        node(
                            1,
                            Self::row_evidence("Alpha", "0", 10.0, read_names),
                            vec![],
                            &[0],
                        ),
                        node(
                            2,
                            Self::row_evidence("Beta", "1", 40.0, read_names),
                            vec![],
                            &[1],
                        ),
                        node(
                            3,
                            Self::row_evidence("Gamma", "2", 70.0, read_names),
                            vec![],
                            &[2],
                        ),
                    ]
                };
                Ok(tree(nodes, vec![0], true))
            }
            super::ObservationRoot::Element { .. } => {
                let mut hydrated = if self.nested_buttons {
                    Self::button_evidence(12.0, true)
                } else {
                    Self::row_evidence("Alpha", "0", 10.0, true)
                };
                hydrated.ref_evidence.available_actions =
                    super::LocatorField::Known(vec![crate::actions::capability::CLICK.into()]);
                let mut observed = tree(vec![node(0, hydrated, vec![], &[])], vec![0], true);
                observed.source =
                    super::ObservationSource::from_root(&root, crate::SnapshotSurface::Window);
                Ok(observed)
            }
            super::ObservationRoot::Application { .. } => panic!("unexpected app root"),
        }
    }

    fn resolve_locator_anchor(
        &self,
        _entry: &crate::RefEntry,
        _base: Option<&crate::NativeHandle>,
        _deadline: crate::Deadline,
    ) -> Result<crate::NativeHandle, crate::AdapterError> {
        Ok(crate::NativeHandle::null())
    }
}

impl crate::adapter::ActionOps for PositionalRowAdapter {}
impl crate::adapter::InputOps for PositionalRowAdapter {}
impl crate::adapter::SystemOps for PositionalRowAdapter {}

#[test]
fn role_only_selected_find_rereads_names_when_positional_row_ids_are_dropped() {
    let adapter = PositionalRowAdapter {
        window_reads: std::sync::atomic::AtomicUsize::new(0),
        nested_buttons: false,
    };
    let query = LocatorQuery {
        identity: crate::IdentityPredicate {
            role: Some("option".into()),
            ..Default::default()
        },
        ..Default::default()
    };
    let request = super::LocatorResolveRequest {
        selection: super::LocatorSelection::First,
        deadline: crate::Deadline::after(500).unwrap(),
        max_raw_depth: 50,
        surface: None,
        materialization: super::LocatorMaterialization::SelectedMatches,
    };
    let resolution = super::resolve_query(
        &adapter,
        &query,
        super::ObservationRoot::Window(&super::test_support::window()),
        &request,
    )
    .expect("uniquely named positional row must remain usable");
    assert_eq!(
        adapter
            .window_reads
            .load(std::sync::atomic::Ordering::SeqCst),
        2
    );
    let refmap = resolution.refmap.expect("refmap");
    let entry = refmap.get("@e1").expect("allocated ref");
    assert_eq!(entry.identity.native_id, None);
    assert_eq!(entry.identity.name.as_deref(), Some("Alpha"));
    assert!(entry.identity.proof.is_unique());
}

#[test]
fn role_only_find_for_repeated_controls_inside_positional_rows_rereads_row_names() {
    let adapter = PositionalRowAdapter {
        window_reads: std::sync::atomic::AtomicUsize::new(0),
        nested_buttons: true,
    };
    let query = LocatorQuery {
        identity: crate::IdentityPredicate {
            role: Some("button".into()),
            ..Default::default()
        },
        ..Default::default()
    };
    let request = super::LocatorResolveRequest {
        selection: super::LocatorSelection::First,
        deadline: crate::Deadline::after(500).unwrap(),
        max_raw_depth: 50,
        surface: None,
        materialization: super::LocatorMaterialization::SelectedMatches,
    };
    let resolution = super::resolve_query(
        &adapter,
        &query,
        super::ObservationRoot::Window(&super::test_support::window()),
        &request,
    )
    .expect("repeated control inside uniquely named positional row must stay usable");
    assert_eq!(
        adapter
            .window_reads
            .load(std::sync::atomic::Ordering::SeqCst),
        2
    );
    let refmap = resolution.refmap.expect("refmap");
    let entry = refmap.get("@e1").expect("allocated ref");
    assert!(entry.identity.proof.is_unique());
    assert!(!entry.scope.chain.is_empty());
}
