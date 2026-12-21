use agent_desktop_core::ProcessIdentity;

use super::*;

fn owners() -> [Owner; 4] {
    [
        Owner::Same(ProcessIdentity::new(100, "a:1")),
        Owner::Same(ProcessIdentity::new(100, "b:2")),
        Owner::Replaced,
        Owner::Gone,
    ]
}

const CLIENTS: [u32; 5] = [1, 2, 3, 4, 5];
const PLACEMENTS: [u8; 3] = [0, 1, 2];
const FRAMES: [u8; 3] = [0, 1, 2];
const COVERS: [CoverAfter; 3] = [
    CoverAfter::Clear,
    CoverAfter::Covered,
    CoverAfter::NotChecked,
];

fn sights() -> Vec<Sight<u8, u8>> {
    let mut all = Vec::new();
    for owner in owners() {
        for client in CLIENTS {
            for placement in PLACEMENTS {
                for frame in FRAMES {
                    all.push(Sight {
                        owner: owner.clone(),
                        client,
                        placement,
                        frame,
                    });
                }
            }
        }
    }
    all
}

fn agreed(before: &Sight<u8, u8>, after: &Sight<u8, u8>) -> bool {
    before == after
}

#[test]
fn an_image_returns_for_every_pair_of_reads_only_when_all_four_facts_agree_and_the_cover_is_not_covered()
 {
    let all = sights();
    let mut images = 0usize;
    for before in &all {
        for after in &all {
            for cover in COVERS {
                let verdict = judge_after(before, after, cover);
                let expected = if !agreed(before, after) {
                    Verdict::Changed
                } else if cover == CoverAfter::Covered {
                    Verdict::Covered
                } else {
                    Verdict::Image
                };
                assert_eq!(verdict, expected);
                images += usize::from(verdict == Verdict::Image);
            }
        }
    }
    assert_eq!(images, all.len() * 2);
}

#[test]
fn each_fact_alone_changes_the_verdict() {
    let base = Sight {
        owner: Owner::Same(ProcessIdentity::new(100, "a:1")),
        client: 1,
        placement: 0u8,
        frame: 0u8,
    };
    let owner = Sight {
        owner: Owner::Gone,
        ..base.clone()
    };
    let client = Sight {
        client: 2,
        ..base.clone()
    };
    let placement = Sight {
        placement: 1,
        ..base.clone()
    };
    let frame = Sight {
        frame: 1,
        ..base.clone()
    };
    for moved in [owner, client, placement, frame] {
        assert_eq!(
            judge_after(&base, &moved, CoverAfter::Clear),
            Verdict::Changed
        );
    }
}
