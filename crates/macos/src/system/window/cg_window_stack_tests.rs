use crate::system::window::cg_window::WindowDictionary;
use crate::system::window::stack_window::StackWindow;
use core_foundation::{
    base::TCFType, boolean::CFBoolean, dictionary::CFDictionary, number::CFNumber, string::CFString,
};

fn dictionary(alpha: Option<i32>) -> WindowDictionary {
    let bounds = CFDictionary::from_CFType_pairs(&[
        (CFString::new("X"), CFNumber::from(10).as_CFType()),
        (CFString::new("Y"), CFNumber::from(20).as_CFType()),
        (CFString::new("Width"), CFNumber::from(30).as_CFType()),
        (CFString::new("Height"), CFNumber::from(40).as_CFType()),
    ]);
    let mut pairs = vec![
        (
            CFString::new("kCGWindowLayer"),
            CFNumber::from(25).as_CFType(),
        ),
        (
            CFString::new("kCGWindowIsOnscreen"),
            CFBoolean::from(true).as_CFType(),
        ),
        (
            CFString::new("kCGWindowOwnerPID"),
            CFNumber::from(77).as_CFType(),
        ),
        (
            CFString::new("kCGWindowNumber"),
            CFNumber::from(9).as_CFType(),
        ),
        (CFString::new("kCGWindowBounds"), bounds.as_CFType()),
    ];
    if let Some(alpha) = alpha {
        pairs.push((
            CFString::new("kCGWindowAlpha"),
            CFNumber::from(alpha).as_CFType(),
        ));
    }
    CFDictionary::from_CFType_pairs(&pairs)
}

#[test]
fn a_dock_level_window_is_read_into_the_stack() {
    let record = StackWindow::from_dictionary(&dictionary(None))
        .unwrap()
        .unwrap();
    assert_eq!(
        (record.pid, record.window_number, record.visible),
        (77, 9, true)
    );
    assert_eq!(record.bounds.width, 30.0);
}

#[test]
fn a_window_without_an_alpha_field_is_opaque() {
    let record = StackWindow::from_dictionary(&dictionary(None))
        .unwrap()
        .unwrap();
    assert_eq!(record.alpha, 1.0);
}

#[test]
fn a_transparent_window_does_not_cover_a_point() {
    let clear = StackWindow::from_dictionary(&dictionary(Some(0)))
        .unwrap()
        .unwrap();
    assert_eq!(clear.alpha, 0.0);
    assert!(!clear.covers(&agent_desktop_core::Point { x: 15.0, y: 25.0 }));
}
