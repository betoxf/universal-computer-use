use super::*;

fn combo(key: &str, modifiers: &[Modifier]) -> KeyCombo {
    KeyCombo {
        key: key.into(),
        modifiers: modifiers.to_vec(),
    }
}

fn edges(steps: &[Step]) -> Vec<(u8, bool)> {
    steps
        .iter()
        .map(|step| match step {
            Step::Key { code, down } => (*code, *down),
            _ => unreachable!(),
        })
        .collect()
}

fn keysym_edges(steps: &[KeysymStep]) -> Vec<(u32, bool)> {
    steps.iter().map(|step| (step.keysym, step.down)).collect()
}

#[test]
fn a_side_modifier_key_is_a_modifier_only_press() {
    let mut modifier_codes = vec![0u8; 16];
    modifier_codes[4] = 9;
    modifier_codes[5] = 13;
    let map = Keymap::new(8, 1, vec![0x61, 0xffe3, 0, 0, 0, 0xffe4], 2, modifier_codes);

    let plan = plan_combo(&map, &combo("rctrl", &[Modifier::LeftCtrl])).unwrap();
    assert_eq!(
        edges(&plan.steps),
        [(9, true), (13, true), (13, false), (9, false)]
    );

    let keysyms = plan_keysyms(&combo("rctrl", &[Modifier::LeftCtrl])).unwrap();
    assert_eq!(
        keysym_edges(&keysyms),
        [
            (0xffe3, true),
            (0xffe4, true),
            (0xffe4, false),
            (0xffe3, false)
        ]
    );

    let lone = plan_keysyms(&combo("lctrl", &[])).unwrap();
    assert_eq!(keysym_edges(&lone), [(0xffe3, true), (0xffe3, false)]);
}

#[test]
fn a_generic_and_a_side_name_for_one_keycode_press_it_once() {
    let mut modifier_codes = vec![0u8; 16];
    modifier_codes[4] = 9;
    let map = Keymap::new(8, 1, vec![0x61, 0xffe3], 2, modifier_codes);

    let plan = plan_combo(&map, &combo("a", &[Modifier::Ctrl, Modifier::LeftCtrl])).unwrap();
    assert_eq!(
        edges(&plan.steps),
        [(9, true), (8, true), (8, false), (9, false)]
    );
}

#[test]
fn combo_delivery_and_refusals() {
    let map = Keymap::sample();
    let plan = plan_combo(
        &map,
        &combo("a", &[Modifier::Ctrl, Modifier::Ctrl, Modifier::Shift]),
    )
    .unwrap();
    assert_eq!(
        edges(&plan.steps),
        [
            (9, true),
            (8, true),
            (10, true),
            (10, false),
            (8, false),
            (9, false)
        ]
    );
    let inferred = plan_combo(&map, &combo("A", &[])).unwrap();
    let explicit = plan_combo(&map, &combo("A", &[Modifier::Shift])).unwrap();
    assert_eq!(edges(&inferred.steps), edges(&explicit.steps));
    assert_eq!(
        edges(&inferred.steps)
            .iter()
            .filter(|(code, down)| *code == 8 && *down)
            .count(),
        1
    );
    let side_explicit = plan_combo(&map, &combo("A", &[Modifier::LeftShift])).unwrap();
    assert_eq!(edges(&inferred.steps), edges(&side_explicit.steps));
    assert_eq!(
        plan_combo(&map, &combo("你", &[])).unwrap_err().code,
        ErrorCode::InvalidArgs
    );
    let bare = Keymap::new(8, 2, vec![0x61, 0x41], 0, Vec::new());
    assert_eq!(
        plan_combo(&bare, &combo("a", &[Modifier::Ctrl]))
            .unwrap_err()
            .code,
        ErrorCode::ActionNotSupported
    );
    let steps = plan_keysyms(&combo(
        "a",
        &[Modifier::Ctrl, Modifier::Alt, Modifier::Ctrl],
    ))
    .unwrap();
    assert_eq!(
        steps.iter().map(|s| (s.keysym, s.down)).collect::<Vec<_>>(),
        [
            (0xffe3, true),
            (0xffe9, true),
            (0x61, true),
            (0x61, false),
            (0xffe9, false),
            (0xffe3, false)
        ]
    );
}
