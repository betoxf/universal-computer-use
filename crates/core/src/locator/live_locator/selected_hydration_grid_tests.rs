use super::test_support::window;
use super::{
    IdentifierEvidence, LocatorField, LocatorMaterialization, LocatorResolveRequest,
    LocatorSelection, ObservationRequest, ObservationRoot, ObservationSource, ObservedTree,
    resolve_query,
};
use crate::{
    AdapterError, ElementIdentifier, LocatorQuery, NativeHandle, Rect,
    adapter::{ActionOps, InputOps, ObservationOps, SystemOps},
};

struct GridAdapter {
    element_token: Option<&'static str>,
    value_only: bool,
}

impl ObservationOps for GridAdapter {
    fn observe_tree(
        &self,
        root: ObservationRoot<'_>,
        request: &ObservationRequest,
    ) -> Result<ObservedTree, AdapterError> {
        let hydrating = request.max_logical_depth == 0;
        let mut evidence = super::test_support::evidence("cell", None);
        if self.value_only {
            evidence.name = if hydrating {
                LocatorField::Absent
            } else {
                LocatorField::Unknown
            };
            evidence.value = if hydrating {
                LocatorField::Known("42".into())
            } else {
                LocatorField::Unknown
            };
        } else {
            evidence.name = if hydrating {
                LocatorField::Known("beta".into())
            } else {
                LocatorField::Unknown
            };
        }
        let mut identifiers =
            IdentifierEvidence::typed([ElementIdentifier::grid_cell(2, 0)], Some(0), true)
                .with_borrowed_name(true);
        if let Some(token) = self.element_token {
            identifiers = identifiers.with_element_token(token);
        }
        evidence.identifiers = identifiers;
        evidence.states = LocatorField::Known(Vec::new());
        evidence.ref_evidence.bounds = LocatorField::Known(bounds());
        evidence.ref_evidence.available_actions =
            LocatorField::Known(vec![crate::actions::capability::CLICK.into()]);
        let mut tree = super::test_support::tree(
            vec![super::test_support::node(0, evidence, Vec::new(), &[])],
            vec![0],
            true,
        );
        if matches!(root, ObservationRoot::Element { .. }) {
            tree.source = ObservationSource::from_root(&root, crate::SnapshotSurface::Window);
        }
        Ok(tree)
    }

    fn resolve_locator_anchor(
        &self,
        _entry: &crate::RefEntry,
        _base: Option<&NativeHandle>,
        _deadline: crate::Deadline,
    ) -> Result<NativeHandle, AdapterError> {
        Ok(NativeHandle::null())
    }

    fn list_windows(
        &self,
        _filter: &crate::adapter::WindowFilter,
        _deadline: crate::Deadline,
    ) -> Result<Vec<crate::WindowInfo>, AdapterError> {
        Ok(vec![window()])
    }
}

impl ActionOps for GridAdapter {}
impl InputOps for GridAdapter {}
impl SystemOps for GridAdapter {}

#[test]
fn a_found_grid_cell_records_the_text_hydration_read_beside_its_position() {
    let query = LocatorQuery {
        identity: crate::IdentityPredicate {
            role: Some("cell".into()),
            ..Default::default()
        },
        ..Default::default()
    };
    let request = LocatorResolveRequest {
        selection: LocatorSelection::First,
        deadline: crate::Deadline::after(5_000).unwrap(),
        max_raw_depth: 50,
        surface: None,
        materialization: LocatorMaterialization::SelectedMatches,
    };

    let resolution = resolve_query(
        &GridAdapter {
            element_token: None,
            value_only: false,
        },
        &query,
        ObservationRoot::Window(&window()),
        &request,
    )
    .expect("a grid cell proven unique by its position resolves");

    let entry = resolution.refmap.unwrap().get("@e1").unwrap().clone();
    assert_eq!(entry.identity.name.as_deref(), Some("beta"));
    assert_eq!(
        entry.identity.native_id,
        Some(ElementIdentifier::grid_cell(2, 0))
    );
    assert!(entry.identity.proof.is_unique());
}

#[test]
fn a_rooted_grid_cell_search_records_the_text_hydration_read_without_whole_window_proof() {
    let query = LocatorQuery {
        identity: crate::IdentityPredicate {
            role: Some("cell".into()),
            ..Default::default()
        },
        ..Default::default()
    };
    let request = LocatorResolveRequest {
        selection: LocatorSelection::First,
        deadline: crate::Deadline::after(5_000).unwrap(),
        max_raw_depth: 50,
        surface: None,
        materialization: LocatorMaterialization::SelectedMatches,
    };
    let root_node =
        super::test_support::node(0, super::test_support::evidence("table", None), vec![], &[]);
    let root_source = ObservationSource::Window {
        window: window(),
        surface: crate::SnapshotSurface::Window,
        renderer_accessibility_forced: false,
    };
    let root_entry = super::materialize::ref_entry(&root_node, &root_source, &query);
    let root_handle = NativeHandle::null();

    let resolution = resolve_query(
        &GridAdapter {
            element_token: Some("token:cell-b2"),
            value_only: false,
        },
        &query,
        ObservationRoot::Element {
            handle: &root_handle,
            entry: &root_entry,
            root_ref: Some("@e0"),
        },
        &request,
    )
    .expect("a rooted token-bearing grid cell resolves");

    let entry = resolution.refmap.unwrap().get("@e1").unwrap().clone();
    assert!(!entry.identity.proof.is_unique());
    assert_eq!(entry.identity.name.as_deref(), Some("beta"));
    assert_eq!(
        entry.identity.native_id,
        Some(ElementIdentifier::grid_cell(2, 0))
    );
}

#[test]
fn a_value_only_grid_cell_records_its_hydrated_value_beside_its_position() {
    let query = LocatorQuery {
        identity: crate::IdentityPredicate {
            role: Some("cell".into()),
            ..Default::default()
        },
        ..Default::default()
    };
    let request = LocatorResolveRequest {
        selection: LocatorSelection::First,
        deadline: crate::Deadline::after(5_000).unwrap(),
        max_raw_depth: 50,
        surface: None,
        materialization: LocatorMaterialization::SelectedMatches,
    };
    let resolution = resolve_query(
        &GridAdapter {
            element_token: Some("cell-b2"),
            value_only: true,
        },
        &query,
        ObservationRoot::Window(&window()),
        &request,
    )
    .expect("a value-only grid cell resolves");

    let entry = resolution.refmap.unwrap().get("@e1").unwrap().clone();
    assert_eq!(entry.identity.name, None);
    assert_eq!(entry.identity.value.as_deref(), Some("42"));
    assert_eq!(
        crate::refs::ref_identity::identity_match(
            &entry,
            &LocatorField::Absent,
            &LocatorField::Known("42".into()),
            &LocatorField::Absent,
            &IdentifierEvidence::typed([ElementIdentifier::grid_cell(2, 0)], Some(0), true)
                .with_element_token("cell-b2"),
        ),
        crate::IdentityMatch::Match
    );
}

fn bounds() -> Rect {
    Rect {
        x: 10.0,
        y: 20.0,
        width: 100.0,
        height: 30.0,
    }
}
