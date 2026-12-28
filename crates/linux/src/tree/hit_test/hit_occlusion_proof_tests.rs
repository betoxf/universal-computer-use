//! Safety property S2, stated before the fix: the cover is the topmost layer
//! that provably takes the point, and when a layer above it might take the
//! point but proves nothing, the receiver is unknown.
//!
//! Pre-fix counterexample: the managed-first scan answered the managed window
//! M for a stack of target T below M below an override-redirect popup P whose
//! input region holds the point, though P is on top and takes it.
//!
//! The input space is finite, so every stack is enumerated against an oracle
//! that reads the layers from the top and stops at the first one that is not
//! ignorable.

use super::*;
use crate::tree::hit_test::tests::stacked;
use crate::tree::test_support::helpers::rect;

const TARGET: u32 = 10;
const POINT: (i32, i32) = (310, 154);
const HOLDS: Extents = Extents {
    x: 300,
    y: 150,
    width: 50,
    height: 50,
};
const MISSES: Extents = Extents {
    x: 900,
    y: 900,
    width: 10,
    height: 10,
};

#[derive(Debug, Clone, Copy)]
enum Managed {
    Shown,
    Hidden,
    Unmapped,
    OtherDesktop,
    Sticky,
    DesktopUnknown,
    DesktopType,
}

#[derive(Debug, Clone, Copy)]
enum Input {
    Holds,
    Excludes,
    Unread,
}

#[derive(Debug, Clone, Copy)]
enum Spec {
    Managed(Managed, bool),
    Override(Input, bool),
}

fn specs() -> Vec<Spec> {
    let mut all = Vec::new();
    for state in [
        Managed::Shown,
        Managed::Hidden,
        Managed::Unmapped,
        Managed::OtherDesktop,
        Managed::Sticky,
        Managed::DesktopUnknown,
        Managed::DesktopType,
    ] {
        for holds in [true, false] {
            all.push(Spec::Managed(state, holds));
        }
    }
    for input in [Input::Holds, Input::Excludes, Input::Unread] {
        for holds in [true, false] {
            all.push(Spec::Override(input, holds));
        }
    }
    all
}

fn stacks(depth: usize) -> Vec<Vec<Spec>> {
    let mut all = vec![Vec::new()];
    let mut previous = vec![Vec::new()];
    for _ in 0..depth {
        let mut next = Vec::new();
        for stack in &previous {
            for spec in specs() {
                let mut longer = stack.clone();
                longer.push(spec);
                next.push(longer);
            }
        }
        all.extend(next.iter().cloned());
        previous = next;
    }
    all
}

#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Covered(u32),
    Maybe,
    Clear,
}

fn oracle(stack: &[Spec]) -> Verdict {
    for (index, spec) in stack.iter().enumerate().rev() {
        let id = 100 + u32::try_from(index).expect("small");
        match *spec {
            Spec::Managed(state, holds) => {
                if !holds
                    || matches!(
                        state,
                        Managed::Hidden
                            | Managed::Unmapped
                            | Managed::OtherDesktop
                            | Managed::DesktopType
                    )
                {
                    continue;
                }
                return match state {
                    Managed::Shown | Managed::Sticky => Verdict::Covered(id),
                    _ => Verdict::Maybe,
                };
            }
            Spec::Override(input, holds) => {
                if !holds {
                    continue;
                }
                return match input {
                    Input::Holds => Verdict::Covered(id),
                    Input::Excludes | Input::Unread => Verdict::Maybe,
                };
            }
        }
    }
    Verdict::Clear
}

fn snapshot_of(stack: &[Spec]) -> StackingSnapshot {
    let mut snapshot = crate::tree::hit_test::tests::windowing((100, 100), vec![]).snapshot;
    snapshot.stack = vec![stacked(TARGET, rect(100, 100, 400, 300))];
    snapshot.override_redirect_above = Vec::new();
    snapshot.override_redirect_receiving = Vec::new();
    snapshot.layers = Vec::new();
    for (index, spec) in stack.iter().enumerate() {
        let id = 100 + u32::try_from(index).expect("small");
        match *spec {
            Spec::Managed(state, holds) => {
                let mut window = stacked(id, if holds { HOLDS } else { MISSES });
                match state {
                    Managed::Shown => {}
                    Managed::Hidden => window.flags.hidden = true,
                    Managed::Unmapped => window.flags.mapped = false,
                    Managed::OtherDesktop => window.desktop = DesktopPlacement::On(1),
                    Managed::Sticky => window.desktop = DesktopPlacement::Sticky,
                    Managed::DesktopUnknown => window.desktop = DesktopPlacement::Unknown,
                    Managed::DesktopType => window.kind = WindowKind::Desktop,
                }
                snapshot.stack.push(window);
                snapshot.layers.push(Layer::Managed(id));
            }
            Spec::Override(input, holds) => {
                let bounds = if holds { HOLDS } else { MISSES };
                snapshot.override_redirect_above.push(bounds);
                if matches!(input, Input::Holds) {
                    snapshot.override_redirect_receiving.push((id, bounds));
                }
                if matches!(input, Input::Excludes) {
                    snapshot.override_redirect_receiving.push((id, MISSES));
                }
                snapshot.layers.push(Layer::OverrideRedirect { id, bounds });
            }
        }
    }
    snapshot
}

fn verdict_of(occlusion: Occlusion) -> Verdict {
    match occlusion {
        Occlusion::CoveredBy { window, .. } => Verdict::Covered(window),
        Occlusion::Clear => Verdict::Clear,
        Occlusion::OverrideRedirectOver | Occlusion::Unknown => Verdict::Maybe,
    }
}

#[test]
fn every_stack_of_up_to_three_layers_is_judged_as_the_topmost_layer_that_is_not_ignorable() {
    let mut checked = 0;
    for depth in 0..=3 {
        for stack in stacks(depth)
            .into_iter()
            .filter(|stack| stack.len() == depth)
        {
            let got = verdict_of(occlusion(&snapshot_of(&stack), TARGET, POINT));
            assert_eq!(got, oracle(&stack), "{stack:?}");
            checked += 1;
        }
    }
    assert_eq!(checked, 1 + 20 + 400 + 8_000);
}

fn managed_first(stack: &[Spec]) -> Verdict {
    let managed = stack
        .iter()
        .enumerate()
        .rev()
        .find_map(|(index, spec)| match spec {
            Spec::Managed(Managed::Shown | Managed::Sticky, true) => {
                Some(100 + u32::try_from(index).expect("small"))
            }
            _ => None,
        });
    if let Some(id) = managed {
        return Verdict::Covered(id);
    }
    oracle(stack)
}

#[test]
fn the_managed_first_scan_named_the_managed_window_under_a_popup_that_takes_the_point() {
    let stack = [
        Spec::Managed(Managed::Shown, true),
        Spec::Override(Input::Holds, true),
    ];
    assert_eq!(managed_first(&stack), Verdict::Covered(100));
    assert_eq!(oracle(&stack), Verdict::Covered(101));
    assert_eq!(
        verdict_of(occlusion(&snapshot_of(&stack), TARGET, POINT)),
        Verdict::Covered(101)
    );
}
