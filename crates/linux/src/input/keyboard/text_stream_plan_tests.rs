use agent_desktop_core::ErrorCode;

use super::*;
use crate::input::keyboard::keymap::Keymap;
use crate::input::step::Step;

#[test]
fn spares_are_assigned_once_across_echo_chunks() {
    let map = Keymap::sample();
    let mut stream = TextStream::new(map, &"你".repeat(4)).expect("a sample keymap");
    let first = stream.plan("你你").expect("a chunk response");
    let second = stream.plan("你你").expect("a chunk response");
    let edits = |plan: &Plan| {
        plan.steps
            .iter()
            .filter(|step| matches!(step, Step::Keymap(_)))
            .count()
    };
    assert_eq!(edits(&first), 1, "the first chunk assigns the spare");
    assert_eq!(edits(&second), 0, "the next chunk reuses the held spare");
    let typed: usize = [&first, &second]
        .iter()
        .map(|plan| {
            plan.steps
                .iter()
                .filter(|step| matches!(step, Step::Key { down: true, .. }))
                .count()
        })
        .sum();
    assert_eq!(typed, 4);
}

#[test]
fn a_crlf_pair_types_as_one_return_instead_of_being_refused() {
    let map = Keymap::new(8, 1, vec![0x61, 0x62, 0xff09, 0xff0d], 0, vec![]);
    let mut stream = TextStream::new(map, "a\r\nb").expect("CRLF is a Return, not a control");
    let plan = stream.plan("a\r\nb").expect("plan the pair");
    let downs = plan
        .steps
        .iter()
        .filter(|step| matches!(step, Step::Key { down: true, .. }))
        .count();
    assert_eq!(downs, 3);
}

#[test]
fn a_lone_carriage_return_is_still_refused_before_the_first_chunk() {
    let map = Keymap::new(8, 1, vec![0x61, 0x62, 0xff09, 0xff0d], 0, vec![]);
    let error = match TextStream::new(map, "a\rb") {
        Ok(_) => panic!("a bare carriage return must be refused"),
        Err(error) => error,
    };
    assert_eq!(error.code, ErrorCode::InvalidArgs);
}

#[test]
fn a_control_character_is_refused_before_the_first_chunk() {
    let map = Keymap::sample();
    let error = match TextStream::new(map, "a\tb") {
        Ok(_) => panic!("a tab can change the target and must be refused"),
        Err(error) => error,
    };
    assert_eq!(error.code, ErrorCode::InvalidArgs);
}
