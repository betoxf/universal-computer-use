use super::*;

const WS_POPUP: u32 = 0x8000_0000;

const EVERY_OP: [WindowOp; 5] = [
    WindowOp::Maximize,
    WindowOp::Minimize,
    WindowOp::Resize {
        width: 100.0,
        height: 100.0,
    },
    WindowOp::Move { x: 0.0, y: 0.0 },
    WindowOp::Restore,
];

fn needed_bit(op: &WindowOp) -> Option<u32> {
    match op {
        WindowOp::Maximize => Some(WS_MAXIMIZEBOX),
        WindowOp::Minimize => Some(WS_MINIMIZEBOX),
        WindowOp::Resize { .. } => Some(WS_THICKFRAME),
        WindowOp::Move { .. } | WindowOp::Restore => None,
    }
}

#[test]
fn every_style_combination_is_gated_only_when_a_caption_is_present() {
    let bits = [
        WS_MAXIMIZEBOX,
        WS_MINIMIZEBOX,
        WS_THICKFRAME,
        WS_CAPTION,
        WS_POPUP,
    ];
    for mask in 0..32u32 {
        let style = bits
            .iter()
            .enumerate()
            .filter(|(index, _)| mask & (1 << index) != 0)
            .fold(0, |style, (_, bit)| style | bit);
        for op in &EVERY_OP {
            let captioned = style & WS_CAPTION == WS_CAPTION;
            let allowed = !captioned || needed_bit(op).is_none_or(|bit| style & bit != 0);
            assert_eq!(
                ensure_window_capability(style, op).is_ok(),
                allowed,
                "style {style:#x} op {op:?}"
            );
        }
    }
}

#[test]
fn a_frameless_popup_can_be_maximized_minimized_and_resized() {
    for op in &EVERY_OP {
        assert!(ensure_window_capability(WS_POPUP, op).is_ok());
    }
}

#[test]
fn a_fixed_size_dialog_is_refused_before_anything_is_sent() {
    let dialog_style = WS_CAPTION | WS_MINIMIZEBOX;
    let error = ensure_window_capability(dialog_style, &WindowOp::Maximize).unwrap_err();
    assert_eq!(error.code, ErrorCode::ActionNotSupported);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
}
