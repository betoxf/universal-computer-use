use super::refuse_when_hidden;
use agent_desktop_core::ErrorCode;

const LEVELS: [Option<u32>; 4] = [None, Some(0x1000), Some(0x2000), Some(0x3000)];
const NODE_COUNTS: [u64; 4] = [0, 1, 2, 500];

#[test]
fn only_a_rootless_walk_of_a_higher_integrity_target_is_refused() {
    for own in LEVELS {
        for target in LEVELS {
            for nodes in NODE_COUNTS {
                let verdict = refuse_when_hidden(own, target, nodes);
                let hidden = matches!((own, target), (Some(own), Some(target)) if target > own)
                    && nodes <= 1;
                assert_eq!(
                    verdict.is_err(),
                    hidden,
                    "own {own:?}, target {target:?}, nodes {nodes}"
                );
                if let Err(error) = verdict {
                    assert_eq!(error.code, ErrorCode::PermDenied);
                }
            }
        }
    }
}
