use agent_desktop_core::{AdapterError, DeliverySemantics, ErrorCode, KeyCombo, Modifier};

use super::key_names::{keysym_for_key, modifier_keysym};
use super::keymap::Keymap;
use super::keysym_step::KeysymStep;
use crate::input::plan::Plan;
use crate::input::step::Step;

/// One entry per distinct keycode. A generic and a side-specific name for the
/// same key (`ctrl` and `lctrl` on a layout where both resolve to Control_L)
/// must not press that keycode twice.
pub(crate) fn modifier_codes(
    map: &Keymap,
    modifiers: &[Modifier],
) -> Result<Vec<(Modifier, u8)>, AdapterError> {
    let mut codes: Vec<(Modifier, u8)> = Vec::new();
    for modifier in agent_desktop_core::dedup_stable(modifiers) {
        let code = map
            .modifier_code(modifier)
            .ok_or_else(|| unmapped_modifier(modifier))?;
        if !codes.iter().any(|(_, existing)| *existing == code) {
            codes.push((modifier.clone(), code));
        }
    }
    Ok(codes)
}

fn unmapped_modifier(modifier: &Modifier) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionNotSupported,
        format!("The keyboard has no {modifier:?} modifier key"),
    )
    .with_details(serde_json::json!({ "physical_delivery_started": false }))
    .with_disposition(DeliverySemantics::not_delivered())
}

pub(crate) fn key_down_steps(codes: &[(Modifier, u8)]) -> Vec<Step> {
    codes
        .iter()
        .map(|(_, code)| Step::Key {
            code: *code,
            down: true,
        })
        .collect()
}

pub(crate) fn key_up_steps(codes: &[(Modifier, u8)]) -> Vec<Step> {
    codes
        .iter()
        .rev()
        .map(|(_, code)| Step::Key {
            code: *code,
            down: false,
        })
        .collect()
}

/// A side-specific modifier name used as the key (`press lctrl+rctrl` parses
/// as key `rctrl` with modifiers `[LeftCtrl]`) is a modifier-only press: the
/// name joins the held modifiers and no key is looked up for it.
pub(crate) fn modifier_only_chord(combo: &KeyCombo) -> Option<Vec<Modifier>> {
    let side = combo.side_modifier_key()?;
    Some(
        combo
            .modifiers
            .iter()
            .cloned()
            .chain(std::iter::once(side))
            .collect(),
    )
}

pub(crate) fn plan_combo(map: &Keymap, combo: &KeyCombo) -> Result<Plan, AdapterError> {
    if let Some(modifiers) = modifier_only_chord(combo) {
        let held = modifier_codes(map, &modifiers)?;
        let mut steps = key_down_steps(&held);
        steps.extend(key_up_steps(&held));
        return Ok(Plan {
            steps,
            release_origin: None,
            receiver: None,
        });
    }
    let keysym = keysym_for_key(&combo.key)?;
    let lookup = map.lookup(keysym).ok_or_else(|| {
        AdapterError::new(
            ErrorCode::InvalidArgs,
            format!("Key '{}' is not on the active keyboard layout", combo.key),
        )
        .with_details(serde_json::json!({ "physical_delivery_started": false }))
        .with_disposition(DeliverySemantics::not_delivered())
    })?;
    let mut held = modifier_codes(map, &combo.modifiers)?;
    let shift_explicit = held
        .iter()
        .any(|(modifier, _)| modifier.generic() == Modifier::Shift);
    if lookup.shift && !shift_explicit {
        let code = map
            .modifier_code(&Modifier::Shift)
            .ok_or_else(|| unmapped_modifier(&Modifier::Shift))?;
        held.push((Modifier::Shift, code));
    }
    let mut steps = key_down_steps(&held);
    steps.push(Step::Key {
        code: lookup.code,
        down: true,
    });
    steps.push(Step::Key {
        code: lookup.code,
        down: false,
    });
    steps.extend(key_up_steps(&held));
    Ok(Plan {
        steps,
        release_origin: None,
        receiver: None,
    })
}

fn held_keysyms(modifiers: &[Modifier]) -> Vec<u32> {
    agent_desktop_core::dedup_stable(modifiers.iter().map(modifier_keysym))
}

pub(crate) fn plan_keysyms(combo: &KeyCombo) -> Result<Vec<KeysymStep>, AdapterError> {
    let edge = |keysym: u32, down: bool| KeysymStep { keysym, down };
    if let Some(modifiers) = modifier_only_chord(combo) {
        let held = held_keysyms(&modifiers);
        let mut steps: Vec<KeysymStep> = held.iter().map(|held| edge(*held, true)).collect();
        steps.extend(held.iter().rev().map(|held| edge(*held, false)));
        return Ok(steps);
    }
    let keysym = keysym_for_key(&combo.key)?;
    let held = held_keysyms(&combo.modifiers);
    let mut steps: Vec<KeysymStep> = held.iter().map(|held| edge(*held, true)).collect();
    steps.push(edge(keysym, true));
    steps.push(edge(keysym, false));
    steps.extend(held.iter().rev().map(|held| edge(*held, false)));
    Ok(steps)
}

#[cfg(test)]
#[path = "key_plan_tests.rs"]
mod tests;
