use super::{ProcessInstance, contradicts_run, same_run};

const BOOT_A: &str = "10e75f56-7acd-43a7-bd90-22951064ee2f";
const BOOT_A_SAME_PREFIX: &str = "10e75f56-0000-4000-8000-000000000000";

fn token(boot: Option<&str>, start: u64) -> String {
    ProcessInstance::from_boot(boot.unwrap_or(""), start).render()
}

#[test]
fn two_tokens_prove_one_run_only_when_both_are_known_and_equal() {
    let known_same = (Some(BOOT_A), Some(BOOT_A));
    let known_other = (Some(BOOT_A), Some(BOOT_A_SAME_PREFIX));
    let unknown_both = (None, None);
    let known_unknown = (Some(BOOT_A), None);
    for (boots, same_start, wanted) in [
        (known_same, true, true),
        (known_same, false, false),
        (known_other, true, false),
        (known_other, false, false),
        (unknown_both, true, false),
        (unknown_both, false, false),
        (known_unknown, true, false),
        (known_unknown, false, false),
    ] {
        let left = token(boots.0, 7);
        let right = token(boots.1, if same_start { 7 } else { 8 });
        assert_eq!(same_run(&left, &right), wanted, "{left} {right}");
    }
}

#[test]
fn a_boot_id_that_differs_after_the_first_eight_digits_is_another_boot() {
    assert!(!same_run(
        &token(Some(BOOT_A), 5),
        &token(Some(BOOT_A_SAME_PREFIX), 5)
    ));
}

#[test]
fn an_unreadable_or_malformed_boot_id_is_unknown_and_never_equal_to_itself() {
    for boot in ["", "\n", "not-a-boot-id", "10e75f56"] {
        let instance = ProcessInstance::from_boot(boot, 3);
        assert!(!instance.is_known());
        let rendered = instance.render();
        assert!(!same_run(&rendered, &rendered));
    }
}

#[test]
fn a_known_token_equals_itself_and_survives_a_render_and_parse() {
    let rendered = token(Some(BOOT_A), 11);
    assert!(same_run(&rendered, &rendered));
    assert!(ProcessInstance::parse(&rendered).is_some_and(|parsed| parsed.is_known()));
}

#[test]
fn a_legacy_or_garbled_token_proves_nothing() {
    for garbled in ["10e75f56:296646", ":5", "", "abc", "unknown:x"] {
        assert!(!same_run(garbled, garbled), "{garbled}");
    }
}

#[test]
fn only_different_start_times_or_two_known_different_boots_contradict() {
    use super::contradicts_run;
    let other_boot = "20e75f56-7acd-43a7-bd90-22951064ee2f";
    for (left, right, wanted) in [
        (token(None, 7), token(None, 7), false),
        (token(None, 7), token(None, 8), true),
        (token(Some(BOOT_A), 7), token(None, 7), false),
        (token(Some(BOOT_A), 7), token(None, 8), true),
        (token(Some(BOOT_A), 7), token(Some(BOOT_A), 7), false),
        (token(Some(BOOT_A), 7), token(Some(other_boot), 7), true),
        ("not-a-token".to_owned(), token(None, 7), true),
    ] {
        assert_eq!(contradicts_run(&left, &right), wanted, "{left} {right}");
    }
}

#[test]
fn a_bus_token_proves_its_own_run_and_contradicts_any_other() {
    let token = "bus:guid::1.5";
    assert!(same_run(token, token));
    assert!(!contradicts_run(token, token));
    assert!(contradicts_run(token, "bus:guid::1.6"));
    assert!(!same_run(token, "bus:guid::1.6"));
    assert!(contradicts_run(token, "0123456789abcdef0123456789abcdef:7"));
}
