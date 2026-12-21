use super::*;

fn combo(key: &str, modifiers: Vec<Modifier>) -> KeyCombo {
    KeyCombo {
        key: key.into(),
        modifiers,
    }
}

fn shape(combo: &KeyCombo) -> Vec<(u16, u64, u64)> {
    plan_steps(combo)
        .unwrap()
        .iter()
        .map(|step| (step.key_code, step.down_flags.bits(), step.up_flags.bits()))
        .collect()
}

const CMD: u64 = 0x10_0000;
const OPT: u64 = 0x08_0000;
const CTRL: u64 = 0x04_0000;
const SHIFT: u64 = 0x02_0000;

#[test]
fn every_side_modifier_has_its_physical_key_and_device_bit() {
    let expected = [
        (Modifier::LeftMeta, 55, CMD | 0x08),
        (Modifier::RightMeta, 54, CMD | 0x10),
        (Modifier::LeftAlt, 58, OPT | 0x20),
        (Modifier::RightAlt, 61, OPT | 0x40),
        (Modifier::LeftCtrl, 59, CTRL | 0x01),
        (Modifier::RightCtrl, 62, CTRL | 0x2000),
        (Modifier::LeftShift, 56, SHIFT | 0x02),
        (Modifier::RightShift, 60, SHIFT | 0x04),
    ];
    for (modifier, code, bits) in expected {
        let (key_code, flags) = side_key(&modifier).unwrap();
        assert_eq!((key_code, flags.bits()), (code, bits), "{modifier:?}");
    }
    assert!(side_key(&Modifier::Meta).is_none());
}

#[test]
fn modifier_only_combos_press_both_sides_and_release_each_own_bit() {
    assert_eq!(
        shape(&combo("rcmd", vec![Modifier::LeftMeta])),
        vec![(55, CMD | 0x08, 0), (54, CMD | 0x18, CMD | 0x08)]
    );
    assert_eq!(
        shape(&combo("ropt", vec![Modifier::LeftAlt])),
        vec![(58, OPT | 0x20, 0), (61, OPT | 0x60, OPT | 0x20)]
    );
    assert_eq!(
        shape(&combo("rshift", vec![Modifier::LeftShift])),
        vec![(56, SHIFT | 0x02, 0), (60, SHIFT | 0x06, SHIFT | 0x02)]
    );
    assert_eq!(
        shape(&combo("rctrl", vec![Modifier::LeftCtrl])),
        vec![(59, CTRL | 0x01, 0), (62, CTRL | 0x2001, CTRL | 0x01)]
    );
}

#[test]
fn a_side_modifier_before_a_key_is_held_across_the_key() {
    assert_eq!(
        shape(&combo("return", vec![Modifier::RightMeta])),
        vec![(54, CMD | 0x10, 0), (36, CMD | 0x10, CMD | 0x10)]
    );
}

#[test]
fn neutral_modifiers_stay_flags_and_duplicates_collapse() {
    assert_eq!(
        shape(&combo("lcmd", vec![Modifier::Shift, Modifier::LeftMeta])),
        vec![(55, SHIFT | CMD | 0x08, SHIFT)]
    );
}

#[test]
fn a_side_specific_command_counts_as_command_held() {
    use agent_desktop_core::DeliverySemantics;
    for side in [Modifier::LeftMeta, Modifier::RightMeta] {
        let combo = combo("a", vec![side]);
        let error =
            std::thread::spawn(move || crate::input::keyboard::keyboard_map::key_code(&combo))
                .join()
                .unwrap()
                .unwrap_err();
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    }
}
