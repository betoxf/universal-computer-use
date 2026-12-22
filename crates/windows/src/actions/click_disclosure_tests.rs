use super::toggle_goal;
use crate::actions::disclosure::ExpandKind;

#[test]
fn only_a_collapsed_or_expanded_state_has_a_toggle_goal() {
    assert_eq!(toggle_goal(Some(ExpandKind::Collapsed)), Some(true));
    assert_eq!(toggle_goal(Some(ExpandKind::Expanded)), Some(false));
    for state in [
        None,
        Some(ExpandKind::PartiallyExpanded),
        Some(ExpandKind::LeafNode),
    ] {
        assert_eq!(toggle_goal(state), None);
    }
}
