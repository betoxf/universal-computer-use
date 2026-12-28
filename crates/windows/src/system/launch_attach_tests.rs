use super::*;

#[test]
fn every_window_ownership_pattern_of_four_instances_has_one_plan() {
    for bits in 0..16u32 {
        let owns: Vec<bool> = (0..4).map(|bit| bits & (1 << bit) != 0).collect();
        let windowed = owns.iter().filter(|owns| **owns).count();
        let expected = match windowed {
            0 => AttachPlan::Spawn,
            1 => AttachPlan::Attach(owns.iter().position(|owns| *owns).unwrap_or(0)),
            _ => AttachPlan::Ambiguous,
        };
        assert_eq!(attach_plan(&owns), expected, "{owns:?}");
    }
}

fn attached() -> LaunchFacts {
    LaunchArrival::Attached.facts()
}

#[test]
fn a_raise_that_was_read_back_is_delivered_verified() {
    let (facts, note) = activation_outcome(attached(), Ok(DeliverySemantics::delivered_verified()));
    assert_eq!(facts.disposition(), DeliverySemantics::delivered_verified());
    assert!(note.is_none());
}

#[test]
fn a_window_already_in_front_sends_nothing() {
    let (facts, _) = activation_outcome(attached(), Ok(DeliverySemantics::not_delivered()));
    assert_eq!(facts.disposition(), DeliverySemantics::not_delivered());
}

#[test]
fn a_raise_sent_without_a_readback_is_delivered_unverified() {
    let (facts, _) = activation_outcome(attached(), Ok(DeliverySemantics::delivered_unverified()));
    assert_eq!(
        facts.disposition(),
        DeliverySemantics::delivered_unverified()
    );
}

#[test]
fn a_refused_raise_names_the_reason_and_claims_no_delivery() {
    let error = AdapterError::new(ErrorCode::AppUnresponsive, "window is not pumping")
        .with_disposition(DeliverySemantics::not_delivered());
    let (facts, note) = activation_outcome(attached(), Err(error));
    assert_eq!(facts.disposition(), DeliverySemantics::not_delivered());
    assert!(note.unwrap().contains("window is not pumping"));
}
