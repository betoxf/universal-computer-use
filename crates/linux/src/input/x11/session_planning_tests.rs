use std::sync::Arc;

use agent_desktop_core::DeliverySemantics;

use crate::input::keyboard::keymap_edit::KeymapEdit;
use crate::input::x11::seam_log_tests::{Logged, roomy};
use crate::input::x11::wire_hooks_tests::fail_at;

#[test]
fn text_planning_recovers_own_pending_remaps_before_reading_the_keymap() {
    use crate::input::held_journal::HeldJournal;
    use crate::input::held_scope::HeldInput;
    for recovery_fails in [false, true] {
        let dir = crate::system::test_support::scratch_dir::ScratchDir::new("ad-planning-remap")
            .into_path();
        let logged = Logged::start();
        let baseline = logged.sink().keymap().expect("a keymap");
        let original = logged.keysyms_of(12);
        logged
            .sink()
            .edit_keymap(&KeymapEdit {
                keycode: 12,
                keysyms: vec![0x01004f60; 2],
            })
            .expect("the pending remap");
        let journal = HeldJournal::at(dir.clone(), logged.scope(), std::process::id());
        journal
            .record(
                &HeldInput::default(),
                &[KeymapEdit {
                    keycode: 12,
                    keysyms: original,
                }],
            )
            .unwrap();
        let sink = if recovery_fails {
            logged.sink_with(fail_at(1))
        } else {
            logged.sink()
        };
        let map = super::read_keymap(
            move || Ok(sink),
            Some(dir.clone()),
            Arc::default(),
            roomy(),
            None,
        );
        if recovery_fails {
            let error = map.expect_err("an unrestored mapping cannot authorize planning");
            assert_eq!(error.disposition, DeliverySemantics::not_delivered());
            assert!(dir.join(format!("{}.json", std::process::id())).exists());
        } else {
            let map = map.expect("recovered map");
            assert_eq!(map, baseline);
            let plans = crate::input::keyboard::text_plan::plan_text(&map, "你").unwrap();
            logged
                .run(plans, &mut || Ok(()), roomy(), None, None)
                .unwrap();
            assert_eq!(logged.sink().keymap().expect("a keymap"), baseline);
            assert!(!dir.join(format!("{}.json", std::process::id())).exists());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
