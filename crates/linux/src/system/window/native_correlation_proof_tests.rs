//! Safety property, checked exhaustively over a finite input space: no client
//! is the `UniqueBijection` of two frames; no frame that neither shows nor is
//! iconified is `UniqueBijection`; a component of one shown frame and one
//! client is always `UniqueBijection`.
//!
//! The space: frame and client titles `{A, B}`, process ids `{1, 2}`, at most
//! three frames and at most three clients, each frame shown, iconified, in
//! neither state, or with an unread state set, each reporting active or not,
//! and the window manager naming no active client or any one client.

use super::fixture::{Shape, client, frame, global, list};
use super::*;
use crate::tree::Extents;

const KINDS: [(u32, &str); 4] = [(1, "A"), (1, "B"), (2, "A"), (2, "B")];

fn frame_kinds() -> Vec<(u32, &'static str, Shape, bool)> {
    let mut kinds = Vec::new();
    for (pid, title) in KINDS {
        for (shape, active) in [
            (Shape::Shown, false),
            (Shape::Shown, true),
            (Shape::Iconified, false),
            (Shape::Iconified, true),
            (Shape::Unshown, false),
            (Shape::Unshown, true),
            (Shape::Unread, false),
        ] {
            kinds.push((pid, title, shape, active));
        }
    }
    kinds
}

fn multisets(kinds: usize, most: usize) -> Vec<Vec<usize>> {
    let mut found = vec![Vec::new()];
    let mut frontier = vec![Vec::new()];
    for _ in 0..most {
        let mut next = Vec::new();
        for chosen in &frontier {
            let from = chosen.last().copied().unwrap_or(0);
            for kind in from..kinds {
                let mut longer: Vec<usize> = chosen.clone();
                longer.push(kind);
                next.push(longer);
            }
        }
        found.extend(next.iter().cloned());
        frontier = next;
    }
    found
}

fn claims(window: &ListedWindow, client: &X11Client) -> bool {
    client.pid == Some(window.frame.pid) && client.title.matches(&window.frame.title)
}

fn components_of_one_shown_frame_and_one_client(
    windows: &[ListedWindow],
    clients: &[X11Client],
) -> Vec<(usize, u32)> {
    let mut found = Vec::new();
    for (index, window) in windows.iter().enumerate() {
        if window.unshown {
            continue;
        }
        let own: Vec<u32> = clients
            .iter()
            .filter(|client| claims(window, client))
            .map(|client| client.id)
            .collect();
        let [only] = own.as_slice() else { continue };
        let shared = windows
            .iter()
            .enumerate()
            .filter(|(other, other_window)| {
                *other != index
                    && !other_window.unshown
                    && clients
                        .iter()
                        .any(|client| client.id == *only && claims(other_window, client))
            })
            .count();
        if shared == 0 {
            found.push((index, *only));
        }
    }
    found
}

fn violates_one_owner_per_client(verdicts: &[NativeCorrelation]) -> bool {
    let mut owned = std::collections::HashSet::new();
    verdicts.iter().any(|verdict| match verdict {
        NativeCorrelation::UniqueBijection(id) => !owned.insert(*id),
        _ => false,
    })
}

fn per_frame_verdicts(windows: &[ListedWindow], clients: &[X11Client]) -> Vec<NativeCorrelation> {
    windows
        .iter()
        .map(
            |window| match match_client(&window.frame, clients).as_slice() {
                [id] => NativeCorrelation::UniqueBijection(*id),
                [] => NativeCorrelation::Incomplete,
                ids => NativeCorrelation::Ambiguous(ids.to_vec()),
            },
        )
        .collect()
}

#[test]
fn every_relation_over_two_titles_two_processes_three_frames_three_clients_keeps_the_safety_property()
 {
    let frames = frame_kinds();
    let mut relations = 0usize;
    let mut with_unique = 0usize;
    let mut broken_by_per_frame_matching = 0usize;
    for chosen in multisets(frames.len(), 3) {
        let windows: Vec<ListedWindow> = chosen
            .iter()
            .map(|kind| {
                let (pid, title, shape, active) = frames[*kind];
                frame(pid, title, shape, active)
            })
            .collect();
        for kinds in multisets(KINDS.len(), 3) {
            let clients: Vec<X11Client> = kinds
                .iter()
                .enumerate()
                .map(|(at, kind)| client(at as u32 + 1, KINDS[*kind].0, KINDS[*kind].1))
                .collect();
            let mut managers = vec![None];
            managers.extend(clients.iter().map(|client| Some(client.id)));
            for manager in managers {
                relations += 1;
                let verdicts = classify(&windows, &list(manager, clients.clone()));
                assert_eq!(verdicts.len(), windows.len());
                assert!(
                    !violates_one_owner_per_client(&verdicts),
                    "two frames own one client: {windows:?} {clients:?} {verdicts:?}"
                );
                for (window, verdict) in windows.iter().zip(&verdicts) {
                    if window.unshown {
                        assert!(
                            !matches!(verdict, NativeCorrelation::UniqueBijection(_)),
                            "a frame in neither state is owned: {windows:?} {clients:?}"
                        );
                    }
                    if let NativeCorrelation::UniqueBijection(id) = verdict {
                        with_unique += 1;
                        let owner = clients.iter().find(|client| client.id == *id);
                        assert!(owner.is_some_and(|client| claims(window, client)));
                    }
                }
                for (index, id) in components_of_one_shown_frame_and_one_client(&windows, &clients)
                {
                    assert_eq!(
                        verdicts[index],
                        NativeCorrelation::UniqueBijection(id),
                        "a lone shown frame and client are not paired: {windows:?} {clients:?}"
                    );
                }
                if violates_one_owner_per_client(&per_frame_verdicts(&windows, &clients)) {
                    broken_by_per_frame_matching += 1;
                }
            }
        }
    }
    assert_eq!(relations, 534_905);
    assert!(with_unique > 0);
    assert!(
        broken_by_per_frame_matching > 0,
        "the per-frame matching has the counterexample the reducer removes"
    );
    eprintln!(
        "relations {relations}, unique verdicts {with_unique}, per-frame counterexamples {broken_by_per_frame_matching}"
    );
}

#[test]
fn per_frame_matching_pairs_two_frames_with_one_client_and_the_reducer_does_not() {
    let windows = [
        frame(1, "A", Shape::Shown, false),
        frame(1, "A", Shape::Shown, false),
    ];
    let clients = [client(7, 1, "A")];
    let per_frame = per_frame_verdicts(&windows, &clients);
    assert_eq!(per_frame, vec![NativeCorrelation::UniqueBijection(7); 2]);
    assert!(violates_one_owner_per_client(&per_frame));
    assert_eq!(
        classify(&windows, &list(Some(7), clients.to_vec())),
        vec![NativeCorrelation::Ambiguous(vec![7]); 2]
    );
}

fn shown(pid: u32, title: &str, active: bool) -> ListedWindow {
    frame(pid, title, Shape::Shown, active)
}

fn verdicts(
    windows: &[ListedWindow],
    active: Option<u32>,
    clients: Vec<X11Client>,
) -> Vec<NativeCorrelation> {
    classify(windows, &list(active, clients))
}

#[test]
fn one_frame_with_two_clients_is_ambiguous() {
    let clients = vec![client(7, 1, "A"), client(8, 1, "A")];
    assert_eq!(
        verdicts(&[shown(1, "A", true)], Some(7), clients),
        vec![NativeCorrelation::Ambiguous(vec![7, 8])]
    );
}

#[test]
fn two_same_titled_frames_one_active_and_the_manager_active_among_the_clients_pair_off() {
    let windows = [shown(1, "A", false), shown(1, "A", true)];
    let clients = vec![client(7, 1, "A"), client(8, 1, "A")];
    assert_eq!(
        verdicts(&windows, Some(8), clients.clone()),
        vec![
            NativeCorrelation::UniqueBijection(7),
            NativeCorrelation::UniqueBijection(8)
        ]
    );
    assert_eq!(
        verdicts(&windows, Some(7), clients),
        vec![
            NativeCorrelation::UniqueBijection(8),
            NativeCorrelation::UniqueBijection(7)
        ]
    );
}

#[test]
fn two_same_titled_frames_stay_tied_unless_exactly_one_is_known_active() {
    let clients = vec![client(7, 1, "A"), client(8, 1, "A")];
    let tied = vec![NativeCorrelation::Ambiguous(vec![7, 8]); 2];
    for windows in [
        [shown(1, "A", false), shown(1, "A", false)],
        [shown(1, "A", true), shown(1, "A", true)],
        [shown(1, "A", true), frame(1, "A", Shape::Unread, false)],
    ] {
        assert_eq!(verdicts(&windows, Some(8), clients.clone()), tied);
    }
    let windows = [shown(1, "A", false), shown(1, "A", true)];
    assert_eq!(verdicts(&windows, None, clients.clone()), tied);
    assert_eq!(verdicts(&windows, Some(99), clients), tied);
}

#[test]
fn three_same_titled_frames_are_all_ambiguous_the_active_one_too() {
    let windows = [
        shown(1, "A", false),
        shown(1, "A", true),
        shown(1, "A", false),
    ];
    let clients = vec![client(7, 1, "A"), client(8, 1, "A"), client(9, 1, "A")];
    assert_eq!(
        verdicts(&windows, Some(8), clients),
        vec![NativeCorrelation::Ambiguous(vec![7, 8, 9]); 3]
    );
}

#[test]
fn a_qt_husk_and_its_live_twin_leave_the_live_one_unique_and_the_husk_incomplete() {
    let windows = [frame(1, "A", Shape::Unshown, false), shown(1, "A", true)];
    assert_eq!(
        verdicts(&windows, Some(7), vec![client(7, 1, "A")]),
        vec![
            NativeCorrelation::Incomplete,
            NativeCorrelation::UniqueBijection(7)
        ]
    );
}

#[test]
fn a_husk_whose_client_no_shown_frame_claims_is_ambiguous_never_unique() {
    let windows = [frame(1, "A", Shape::Unshown, false)];
    assert_eq!(
        verdicts(&windows, None, vec![client(7, 1, "A")]),
        vec![NativeCorrelation::Ambiguous(vec![7])]
    );
}

#[test]
fn a_gtk3_popup_frame_with_no_client_is_incomplete() {
    let windows = [shown(1, "A", true), shown(1, "menu", false)];
    assert_eq!(
        verdicts(&windows, Some(7), vec![client(7, 1, "A")]),
        vec![
            NativeCorrelation::UniqueBijection(7),
            NativeCorrelation::Incomplete
        ]
    );
}

#[test]
fn a_helper_frame_of_another_process_is_incomplete_and_takes_no_client() {
    let windows = [shown(1, "A", true), shown(2, "A", false)];
    assert_eq!(
        verdicts(&windows, Some(7), vec![client(7, 1, "A")]),
        vec![
            NativeCorrelation::UniqueBijection(7),
            NativeCorrelation::Incomplete
        ]
    );
}

#[test]
fn two_qt_windows_with_no_accessible_title_are_never_unique() {
    let place = |x| Extents {
        x,
        y: 0,
        width: 10,
        height: 10,
    };
    let windows = [
        global(shown(1, "", false), place(900)),
        global(shown(1, "", false), place(950)),
    ];
    let clients = vec![client(7, 1, "Help"), client(8, 1, "Index")];
    assert_eq!(
        verdicts(&windows, None, clients),
        vec![NativeCorrelation::Ambiguous(vec![7, 8]); 2]
    );
}

#[test]
fn a_qt_window_with_no_accessible_title_takes_the_only_client_of_its_process() {
    let windows = [global(
        shown(1, "", false),
        Extents {
            x: 900,
            y: 0,
            width: 10,
            height: 10,
        },
    )];
    assert_eq!(
        verdicts(&windows, None, vec![client(7, 1, "Help")]),
        vec![NativeCorrelation::UniqueBijection(7)]
    );
}

#[test]
fn a_frame_with_an_unread_state_set_is_not_a_husk() {
    let windows = [frame(1, "A", Shape::Unread, false)];
    assert_eq!(
        verdicts(&windows, None, vec![client(7, 1, "A")]),
        vec![NativeCorrelation::UniqueBijection(7)]
    );
}
