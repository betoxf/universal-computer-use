use super::*;

fn chord(
    cmd_char: Option<&str>,
    modifiers: Option<i64>,
    virtual_key: Option<i64>,
) -> Option<String> {
    MenuShortcut {
        cmd_char: cmd_char.map(str::to_owned),
        modifiers,
        virtual_key,
    }
    .chord()
}

#[test]
fn command_is_implied_unless_the_no_command_bit_is_set() {
    assert_eq!(chord(Some("N"), Some(0), None).as_deref(), Some("cmd+n"));
    assert_eq!(chord(Some("N"), None, None), None);
    assert_eq!(chord(Some("X"), Some(1 << 3), None).as_deref(), Some("x"));
}

#[test]
fn only_absent_modifiers_default_to_command() {
    use accessibility_sys::{
        kAXErrorAttributeUnsupported, kAXErrorCannotComplete, kAXErrorFailure, kAXErrorNoValue,
    };

    for (modifiers, expected) in [
        (Err(kAXErrorNoValue), Some("cmd+n")),
        (Err(kAXErrorAttributeUnsupported), Some("cmd+n")),
        (Ok(Some(0)), Some("cmd+n")),
        (Ok(None), None),
        (Err(kAXErrorCannotComplete), None),
        (Err(kAXErrorFailure), None),
    ] {
        let read = MenuShortcutRead {
            cmd_char: Ok("N".to_owned()),
            modifiers,
            virtual_key: Err(kAXErrorNoValue),
        };
        assert_eq!(read.lenient().chord().as_deref(), expected);
    }
}

#[test]
fn every_modifier_combination_formats_in_one_fixed_order() {
    let expected = [
        (0, "cmd+k"),
        (1, "shift+cmd+k"),
        (2, "alt+cmd+k"),
        (3, "alt+shift+cmd+k"),
        (4, "ctrl+cmd+k"),
        (5, "ctrl+shift+cmd+k"),
        (6, "ctrl+alt+cmd+k"),
        (7, "ctrl+alt+shift+cmd+k"),
        (8, "k"),
        (9, "shift+k"),
        (10, "alt+k"),
        (11, "alt+shift+k"),
        (12, "ctrl+k"),
        (13, "ctrl+shift+k"),
        (14, "ctrl+alt+k"),
        (15, "ctrl+alt+shift+k"),
    ];
    for (mask, text) in expected {
        assert_eq!(chord(Some("K"), Some(mask), None).as_deref(), Some(text));
    }
}

#[test]
fn modifier_bits_outside_the_documented_four_omit_the_chord() {
    assert_eq!(chord(Some("K"), Some(1 << 4), None), None);
    assert_eq!(chord(Some("K"), Some(-1), None), None);
}

#[test]
fn virtual_keys_with_names_beat_the_reported_character() {
    assert_eq!(
        chord(Some("\u{f728}"), Some(0), Some(117)).as_deref(),
        Some("cmd+forwarddelete")
    );
    assert_eq!(chord(None, Some(0), Some(126)).as_deref(), Some("cmd+up"));
    assert_eq!(chord(None, Some(8), Some(122)).as_deref(), Some("f1"));
    assert_eq!(
        chord(None, Some(0), Some(36)).as_deref(),
        Some("cmd+return")
    );
}

#[test]
fn every_named_key_round_trips_through_its_virtual_key_code() {
    for name in NAMED_KEYS.split_whitespace() {
        let code = crate::input::keyboard::keyboard_map::key_name_to_code(name).unwrap();
        assert_eq!(named_key(i64::from(code)), Some(name));
    }
}

#[test]
fn keys_that_press_cannot_send_are_omitted() {
    assert_eq!(chord(None, Some(0), None), None);
    assert_eq!(chord(Some(""), Some(0), None), None);
    assert_eq!(chord(Some("+"), Some(0), None), None);
    assert_eq!(chord(Some("\u{1F600}"), Some(0), None), None);
    assert_eq!(chord(Some("AB"), Some(0), None), None);
    assert_eq!(chord(None, Some(0), Some(0)), None);
    assert_eq!(chord(None, Some(0), Some(-5)), None);
}

#[test]
fn characters_map_to_press_key_names() {
    assert_eq!(chord(Some(","), Some(0), None).as_deref(), Some("cmd+,"));
    assert_eq!(chord(Some("5"), Some(0), None).as_deref(), Some("cmd+5"));
    assert_eq!(
        chord(Some(" "), Some(0), None).as_deref(),
        Some("cmd+space")
    );
    assert_eq!(
        chord(Some("\r"), Some(0), None).as_deref(),
        Some("cmd+return")
    );
}
