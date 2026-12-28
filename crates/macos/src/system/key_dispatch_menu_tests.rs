use super::*;

fn combo(modifiers: Vec<Modifier>) -> KeyCombo {
    KeyCombo {
        key: "a".into(),
        modifiers,
    }
}

#[test]
fn menu_shortcut_requires_one_character() {
    assert_eq!(single_uppercase_character("a").as_deref(), Some("A"));
    assert!(single_uppercase_character("enter").is_none());
}

#[test]
fn menu_shortcut_matches_punctuation_by_name_and_symbol() {
    assert_eq!(single_uppercase_character("comma").as_deref(), Some(","));
    assert_eq!(single_uppercase_character(",").as_deref(), Some(","));
}

#[test]
fn menu_modifier_encoding_distinguishes_command_from_no_command() {
    assert_eq!(
        combo_to_ax_modifiers(&combo(vec![Modifier::Meta, Modifier::Alt])),
        MODIFIER_OPTION
    );
    assert_eq!(
        combo_to_ax_modifiers(&combo(vec![Modifier::Alt])),
        MODIFIER_OPTION | MODIFIER_NO_COMMAND
    );
    assert_ne!(
        combo_to_ax_modifiers(&combo(vec![Modifier::Meta, Modifier::Alt])),
        combo_to_ax_modifiers(&combo(vec![Modifier::Alt]))
    );
}

#[test]
fn malformed_menu_modifier_values_are_not_command_shortcuts() {
    assert!(normalize_menu_modifiers(-1).is_err());
    assert!(normalize_menu_modifiers(1 << 8).is_err());
    assert_eq!(
        normalize_menu_modifiers(MODIFIER_NO_COMMAND as i64).unwrap(),
        MODIFIER_NO_COMMAND
    );
}

fn facts(cmd_char: Result<&str, i32>, modifiers: Result<Option<i64>, i32>) -> MenuShortcutRead {
    MenuShortcutRead {
        cmd_char: cmd_char.map(str::to_owned),
        modifiers,
        virtual_key: Ok(None),
    }
}

fn outcome(read: MenuShortcutRead) -> Result<bool, (ErrorCode, String)> {
    shortcut_matches(read, "A", MODIFIER_OPTION).map_err(|error| {
        let detail = error
            .details
            .map(|details| details.to_string())
            .unwrap_or_default();
        (error.code, detail)
    })
}

#[test]
fn matching_character_and_modifiers_match() {
    let read = facts(Ok("a"), Ok(Some(MODIFIER_OPTION as i64)));
    assert_eq!(outcome(read), Ok(true));
    assert_eq!(outcome(facts(Ok("a"), Ok(Some(0)))), Ok(false));
}

#[test]
fn non_numeric_modifiers_are_malformed_only_after_a_character_match() {
    let (code, detail) = outcome(facts(Ok("a"), Ok(None))).unwrap_err();
    assert_eq!(code, ErrorCode::AppUnresponsive);
    assert!(detail.contains("menu_modifier_value_invalid"));
    assert_eq!(outcome(facts(Ok("b"), Ok(None))), Ok(false));
}

#[test]
fn modifier_failure_is_a_read_error_unless_the_attribute_is_absent() {
    let failure = accessibility_sys::kAXErrorFailure;
    let (code, detail) = outcome(facts(Ok("a"), Err(failure))).unwrap_err();
    assert_eq!(code, ErrorCode::ActionFailed);
    assert!(detail.contains("AXMenuItemCmdModifiers"));
    assert!(detail.contains(&failure.to_string()));
    for absent in [
        accessibility_sys::kAXErrorNoValue,
        accessibility_sys::kAXErrorAttributeUnsupported,
    ] {
        assert_eq!(outcome(facts(Ok("a"), Err(absent))), Ok(false));
    }
    let (code, _) = outcome(facts(
        Ok("a"),
        Err(accessibility_sys::kAXErrorCannotComplete),
    ))
    .unwrap_err();
    assert_eq!(code, ErrorCode::Timeout);
    assert_eq!(outcome(facts(Ok("b"), Err(failure))), Ok(false));
}

#[test]
fn absent_character_never_matches_and_other_failures_name_the_character() {
    for absent in [
        accessibility_sys::kAXErrorNoValue,
        accessibility_sys::kAXErrorAttributeUnsupported,
        accessibility_sys::kAXErrorNotImplemented,
        accessibility_sys::kAXErrorFailure,
    ] {
        assert_eq!(outcome(facts(Err(absent), Err(absent))), Ok(false));
    }
    let (code, detail) = outcome(facts(
        Err(accessibility_sys::kAXErrorInvalidUIElement),
        Ok(Some(0)),
    ))
    .unwrap_err();
    assert_eq!(code, ErrorCode::StaleRef);
    assert!(detail.contains("AXMenuItemCmdChar"));
}

#[test]
fn over_long_character_is_a_read_error_naming_the_character() {
    let truncated = i32::MIN + 1;
    let (code, detail) = outcome(facts(Err(truncated), Ok(Some(0)))).unwrap_err();
    assert_eq!(code, ErrorCode::ActionFailed);
    assert!(detail.contains("AXMenuItemCmdChar"));
    assert!(detail.contains(&truncated.to_string()));
}

#[test]
fn batch_failure_reads_as_that_error_for_each_attribute() {
    let timeout = accessibility_sys::kAXErrorCannotComplete;
    let (code, detail) = outcome(facts(Err(timeout), Err(timeout))).unwrap_err();
    assert_eq!(code, ErrorCode::Timeout);
    assert!(detail.contains("AXMenuItemCmdChar"));
    let absent = accessibility_sys::kAXErrorNoValue;
    assert_eq!(outcome(facts(Err(absent), Err(absent))), Ok(false));
}
