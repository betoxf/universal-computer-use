use super::*;

const UNSHIFTED_ROWS: [(&str, u32); 4] = [
    ("1234567890-=", 2),
    ("qwertyuiop[]", 16),
    ("asdfghjkl;'", 30),
    ("zxcvbnm,./", 44),
];
const SHIFTED_ROWS: [(&str, &str); 3] = [
    ("!@#$%^&*()_+", "1234567890-="),
    ("{}:\"", "[];'"),
    ("<>?", ",./"),
];

fn evdev_of_unshifted(ch: char) -> Option<u32> {
    match ch {
        '`' => Some(41),
        '\\' => Some(43),
        ' ' => Some(57),
        _ => UNSHIFTED_ROWS
            .iter()
            .find_map(|(row, first)| row.chars().position(|c| c == ch).map(|i| first + i as u32)),
    }
}

fn expected_stroke(ch: char) -> (u32, bool) {
    if ch.is_ascii_uppercase() {
        return (evdev_of_unshifted(ch.to_ascii_lowercase()).unwrap(), true);
    }
    if let Some(code) = evdev_of_unshifted(ch) {
        return (code, false);
    }
    let pairs = SHIFTED_ROWS
        .iter()
        .flat_map(|(shifted, base)| shifted.chars().zip(base.chars()))
        .chain([('~', '`'), ('|', '\\')]);
    for (shifted, base) in pairs {
        if shifted == ch {
            return (evdev_of_unshifted(base).unwrap(), true);
        }
    }
    unreachable!("no expectation for {ch:?}")
}

#[test]
fn every_printable_ascii_keysym_maps_to_the_us_evdev_code_and_shift_level() {
    for ch in (0x20_u8..=0x7e).map(char::from) {
        let (code, shift) = expected_stroke(ch);
        let stroke =
            stroke_for_keysym(ch as u32).unwrap_or_else(|| panic!("{ch:?} is not in the map"));
        assert_eq!(stroke.code, code, "code of {ch:?}");
        assert_eq!(
            stroke.modifiers == ModifierMask::SHIFT,
            shift,
            "shift of {ch:?}"
        );
    }
}

#[test]
fn named_keysyms_map_to_their_evdev_codes() {
    let expected = [
        (0xff0d, 28),
        (0xff09, 15),
        (0xff08, 14),
        (0xff1b, 1),
        (0xffff, 111),
        (0xff52, 103),
        (0xff54, 108),
        (0xff51, 105),
        (0xff53, 106),
        (0xff50, 102),
        (0xff57, 107),
        (0xff55, 104),
        (0xff56, 109),
    ];
    for (keysym, code) in expected {
        assert_eq!(
            stroke_for_keysym(keysym).map(|s| s.code),
            Some(code),
            "{keysym:x}"
        );
    }
}

#[test]
fn keysyms_outside_the_map_have_no_stroke() {
    for keysym in [0xe9, 0x20ac, 0x0100_4f60, 0x07, 0xffbe] {
        assert_eq!(stroke_for_keysym(keysym), None, "{keysym:x}");
    }
}

#[test]
fn modifier_keysyms_are_modifier_state_and_never_keys() {
    assert_eq!(modifier_of(0xffe1), Some(ModifierMask::SHIFT));
    assert_eq!(modifier_of(0xffe4), Some(ModifierMask::CONTROL));
    assert_eq!(modifier_of(0xffe9), Some(ModifierMask::ALT));
    assert_eq!(modifier_of(0xffeb), Some(ModifierMask::SUPER));
    assert_eq!(modifier_of(0x61), None);
}

#[test]
fn the_embedded_map_keeps_every_keycode_inside_one_byte() {
    assert!(embedded().keys.iter().all(|key| key.code <= 255));
}

#[test]
fn multiline_xkbcommon_key_blocks_detect_multi_group_and_parse_group1() {
    let multi = r#"
xkb_keymap {
xkb_keycodes "evdev" {
    <AD01> = 24;
};
xkb_symbols "pc+us+ru:2" {
    key <AD01> {
        type[group1]= "ALPHABETIC",
        type[group2]= "ALPHABETIC",
        symbols[Group1]= [ 0x71, 0x51 ],
        symbols[Group2]= [ Cyrillic_shorti, Cyrillic_SHORTI ]
    };
};
};
"#;
    let parsed = KeyTable::parse(multi);
    assert!(!parsed.single_group());
    assert_eq!(parsed.stroke_for_keysym(0x71).map(|s| s.code), Some(16));

    let single = r#"
xkb_keymap {
xkb_keycodes "evdev" {
    <AD01> = 24;
};
xkb_symbols "pc+us" {
    key <AD01> {
        type[group1]= "ALPHABETIC",
        symbols[Group1]= [ 0x71, 0x51 ]
    };
};
};
"#;
    let parsed_single = KeyTable::parse(single);
    assert!(parsed_single.single_group());
    assert_eq!(
        parsed_single.stroke_for_keysym(0x71).map(|s| s.code),
        Some(16)
    );
}

#[test]
fn single_layout_key_with_explicit_actions_stays_single_group() {
    let keymap = r#"
xkb_keymap {
xkb_keycodes "evdev" {
    <CAPS> = 66;
    <AD01> = 24;
};
xkb_symbols "pc+us+ctrl(nocaps)" {
    key <CAPS> {
        symbols[Group1]= [ Control_L ],
        actions[Group1]= [ SetMods(modifiers=Control) ]
    };
    key <AD01> { [ q, Q ] };
};
};
"#;
    let parsed = KeyTable::parse(keymap);
    assert!(parsed.single_group());
    assert_eq!(parsed.stroke_for_keysym(0x71).map(|s| s.code), Some(16));
}

#[test]
fn level_two_altgr_keysym_and_sub_offset_keycode_are_handled_safely() {
    let map = r#"xkb_keymap {
xkb_keycodes {
    <BAD> = 4;
    <AD01> = 24;
};
xkb_symbols {
    key <BAD>  { [ 0x61 ] };
    key <AD01> { [ 0x71, 0x51, 0x40 ] };
};
};"#;
    let table = KeyTable::parse(map);
    assert_eq!(table.stroke_for_keysym(0x61), None);
    let at = table
        .stroke_for_keysym(0x40)
        .expect("level-2 @ maps to AltGr");
    assert_eq!(at.code, 16);
    assert_eq!(at.modifiers, ModifierMask::ALTGR);
}
