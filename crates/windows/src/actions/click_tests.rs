use super::{
    ClickActivationPolicy, ClickHandlers, ClickOffers, readback_proves_effect, run_click_chain,
};
use agent_desktop_core::{
    AdapterError, Deadline, DeliveryOutcome, DeliverySemantics, ErrorCode, InteractionPolicy,
};
use std::cell::Cell;

#[test]
fn a_list_readback_proves_the_effect_only_when_no_native_combo_owns_the_item() {
    for owned in [false, true] {
        for selected in [false, true] {
            assert_eq!(
                readback_proves_effect(owned, selected),
                selected && !owned,
                "owned={owned} selected={selected}"
            );
        }
    }
}

fn run_with_offers(
    offers: ClickOffers,
    activation: ClickActivationPolicy,
    policy: InteractionPolicy,
    called: &Cell<u32>,
) -> Result<(), AdapterError> {
    let mut record = || {
        called.set(called.get() + 1);
        Ok(DeliveryOutcome::from_delivery(true, false))
    };
    let mut unused = || Ok(DeliveryOutcome::NotDelivered);
    let mut unused_a = || Ok(DeliveryOutcome::NotDelivered);
    let mut unused_b = || Ok(DeliveryOutcome::NotDelivered);
    let mut unused_c = || Ok(DeliveryOutcome::NotDelivered);
    let mut press = || {
        called.set(called.get() + 1);
        Ok(DeliveryOutcome::from_delivery(true, false))
    };
    let mut invoke = || {
        called.set(called.get() + 1);
        Ok(DeliveryOutcome::from_delivery(true, false))
    };
    let handlers = if offers.item {
        ClickHandlers {
            tab: &mut unused,
            combo: &mut unused_a,
            select: &mut record,
            press: &mut press,
            invoke: &mut invoke,
            select_container: &mut unused_b,
        }
    } else {
        ClickHandlers {
            tab: &mut unused,
            combo: &mut unused_a,
            select: &mut unused_c,
            press: &mut press,
            invoke: &mut invoke,
            select_container: &mut unused_b,
        }
    };
    run_click_chain(
        offers,
        handlers,
        policy,
        Deadline::standard().expect("deadline"),
        activation,
    )
    .map(|_| ())
}

#[test]
fn a_headless_window_click_refuses_legacy_and_invoke_activations_before_dispatch() {
    let cases = [
        (
            "open_sheet_both",
            ClickOffers {
                default_action: true,
                invokable: true,
                ..Default::default()
            },
        ),
        (
            "legacy_only",
            ClickOffers {
                default_action: true,
                ..Default::default()
            },
        ),
        (
            "invoke_only",
            ClickOffers {
                invokable: true,
                ..Default::default()
            },
        ),
    ];
    for (label, offers) in cases {
        let called = Cell::new(0);
        let error = run_with_offers(
            offers,
            ClickActivationPolicy::RequireHeadedActivation,
            InteractionPolicy::headless(),
            &called,
        )
        .expect_err(label);

        assert_eq!(error.code, ErrorCode::PolicyDenied, "{label}");
        assert_eq!(
            error.disposition,
            DeliverySemantics::not_delivered(),
            "{label}"
        );
        assert_eq!(called.get(), 0, "{label} must refuse before dispatch");

        run_with_offers(
            offers,
            ClickActivationPolicy::RequireHeadedActivation,
            InteractionPolicy::headed(),
            &called,
        )
        .expect(label);
        assert_eq!(called.get(), 1, "{label} must dispatch when headed");
    }
}

#[test]
fn a_headless_window_click_still_selects_and_a_ref_click_still_activates() {
    let selected = Cell::new(0);
    run_with_offers(
        ClickOffers {
            item: true,
            default_action: true,
            ..Default::default()
        },
        ClickActivationPolicy::RequireHeadedActivation,
        InteractionPolicy::headless(),
        &selected,
    )
    .expect("selection stays headless");
    assert_eq!(selected.get(), 1);

    let called = Cell::new(0);
    run_with_offers(
        ClickOffers {
            default_action: true,
            invokable: true,
            ..Default::default()
        },
        ClickActivationPolicy::ClassifiedByRef,
        InteractionPolicy::headless(),
        &called,
    )
    .expect("a ref click is classified before it runs");
    assert_eq!(called.get(), 1);
}
