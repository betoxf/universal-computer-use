use super::AllowedActions;

fn bytes(atoms: &[u32]) -> Vec<u8> {
    atoms.iter().flat_map(|atom| atom.to_ne_bytes()).collect()
}

#[test]
fn an_absent_or_malformed_list_is_no_evidence() {
    let wanted = [10, 20, 30];
    let unknown = AllowedActions::default();
    assert_eq!(AllowedActions::decode(0, &[], 0, wanted), unknown);
    assert_eq!(AllowedActions::decode(8, &[0; 4], 0, wanted), unknown);
    assert_eq!(AllowedActions::decode(32, &[0; 7], 0, wanted), unknown);
    assert_eq!(
        AllowedActions::decode(32, &bytes(&[10]), 4, wanted),
        unknown
    );
}

#[test]
fn a_listed_property_names_exactly_what_is_allowed() {
    let wanted = [10, 20, 30];
    let read = |listed: &[u32]| AllowedActions::decode(32, &bytes(listed), 0, wanted);
    let allowed = |maximize, resize| AllowedActions {
        maximize: Some(maximize),
        resize: Some(resize),
    };
    assert_eq!(read(&[]), allowed(false, false));
    assert_eq!(read(&[99]), allowed(false, false));
    assert_eq!(read(&[10]), allowed(false, false));
    assert_eq!(read(&[20]), allowed(false, false));
    assert_eq!(read(&[10, 20]), allowed(true, false));
    assert_eq!(read(&[30]), allowed(false, true));
    assert_eq!(read(&[30, 10, 20, 99]), allowed(true, true));
}
