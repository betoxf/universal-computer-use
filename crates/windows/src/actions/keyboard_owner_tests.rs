#![cfg(all(test, target_os = "windows"))]

use agent_desktop_core::{ProcessId, ProcessIdentity};

use super::imp::{GuiFocus, Win32FocusReader, collect_native_owner};
use super::{KeyboardOwnerState, keyboard_owner_state};

const TARGET_PID: u32 = 42;
const FOREIGN_PID: u32 = 77;
const FRAME_HOST_PID: u32 = 99;
const FOREGROUND_THREAD: u32 = 11;
const POPOVER_WINDOW: isize = 0x300;
const CHILD_WINDOW: isize = 0x301;
const OWNER_WINDOW: isize = 0x100;

struct FakeReader {
    foreground_reads: Vec<Option<isize>>,
    foreground_read: usize,
    thread_process: Vec<(isize, u32, u32)>,
    hosted: Option<u32>,
    gui: Option<GuiFocus>,
    roots: Vec<(isize, isize)>,
    instance_checks: Vec<bool>,
    instance_check: usize,
    instance_calls: Vec<u32>,
}

impl FakeReader {
    fn popup() -> Self {
        Self {
            foreground_reads: vec![Some(POPOVER_WINDOW), Some(POPOVER_WINDOW)],
            foreground_read: 0,
            thread_process: vec![
                (POPOVER_WINDOW, FOREGROUND_THREAD, TARGET_PID),
                (CHILD_WINDOW, FOREGROUND_THREAD, TARGET_PID),
            ],
            hosted: None,
            gui: Some(GuiFocus {
                focus: Some(CHILD_WINDOW),
                active: Some(POPOVER_WINDOW),
            }),
            roots: vec![
                (POPOVER_WINDOW, POPOVER_WINDOW),
                (CHILD_WINDOW, POPOVER_WINDOW),
            ],
            instance_checks: vec![true, true],
            instance_check: 0,
            instance_calls: Vec::new(),
        }
    }
}

impl Win32FocusReader for FakeReader {
    fn foreground_window(&mut self) -> Option<isize> {
        let value = self
            .foreground_reads
            .get(self.foreground_read)
            .copied()
            .flatten();
        self.foreground_read += 1;
        value
    }

    fn thread_and_process(&mut self, handle: isize) -> (Option<u32>, Option<u32>) {
        self.thread_process
            .iter()
            .find(|(window, _, _)| *window == handle)
            .map(|(_, thread, process)| (Some(*thread), Some(*process)))
            .unwrap_or((None, None))
    }

    fn hosted_application_pid(&mut self, _handle: isize) -> Option<u32> {
        self.hosted
    }

    fn gui_thread_info(&mut self, _thread: u32) -> Option<GuiFocus> {
        self.gui
    }

    fn root_of_hwnd(&mut self, handle: isize) -> Option<isize> {
        self.roots
            .iter()
            .find(|(window, _)| *window == handle)
            .map(|(_, root)| *root)
    }

    fn instance_matches(&mut self, pid: u32, _instance: &str) -> bool {
        self.instance_calls.push(pid);
        let answer = self
            .instance_checks
            .get(self.instance_check)
            .copied()
            .unwrap_or(true);
        self.instance_check += 1;
        answer
    }
}

fn target() -> ProcessIdentity {
    ProcessIdentity::new(ProcessId::new(TARGET_PID), "windows-proc-v1:1:2")
}

fn verdict(reader: &mut FakeReader) -> KeyboardOwnerState {
    let snapshot = collect_native_owner(reader, &target());
    keyboard_owner_state(TARGET_PID, POPOVER_WINDOW, &snapshot)
}

#[test]
fn a_valid_owned_popup_is_accepted() {
    let mut reader = FakeReader::popup();

    assert_eq!(verdict(&mut reader), KeyboardOwnerState::Verified);
    assert_eq!(reader.instance_calls, [TARGET_PID, TARGET_PID]);
}

#[test]
fn a_foreign_native_foreground_owner_is_refused() {
    let mut reader = FakeReader::popup();
    reader.thread_process[0].2 = FOREIGN_PID;

    assert_eq!(verdict(&mut reader), KeyboardOwnerState::ForeignForeground);
    assert_eq!(
        reader.instance_calls,
        [FOREIGN_PID, TARGET_PID],
        "the observed foreground pid is the one checked, not the requested target"
    );
}

#[test]
fn a_foreign_hosted_child_under_the_matching_root_is_refused() {
    let mut reader = FakeReader::popup();
    reader.thread_process[1].2 = FOREIGN_PID;

    assert_eq!(verdict(&mut reader), KeyboardOwnerState::ForeignFocus);
}

#[test]
fn a_null_focus_window_is_not_replaced_by_the_active_window() {
    let mut reader = FakeReader::popup();
    reader.gui = Some(GuiFocus {
        focus: None,
        active: Some(POPOVER_WINDOW),
    });

    assert_eq!(verdict(&mut reader), KeyboardOwnerState::NoKeyboardFocus);
}

#[test]
fn a_foreground_change_between_reads_is_refused() {
    let mut reader = FakeReader::popup();
    reader.foreground_reads = vec![Some(POPOVER_WINDOW), Some(OWNER_WINDOW)];

    assert_eq!(verdict(&mut reader), KeyboardOwnerState::ForegroundChanged);
}

#[test]
fn an_instance_mismatch_on_either_window_is_refused() {
    let mut foreground = FakeReader::popup();
    foreground.instance_checks = vec![false, true];
    assert_eq!(
        verdict(&mut foreground),
        KeyboardOwnerState::InstanceMismatch
    );

    let mut focus = FakeReader::popup();
    focus.instance_checks = vec![true, false];
    assert_eq!(verdict(&mut focus), KeyboardOwnerState::InstanceMismatch);
}

#[test]
fn a_hosted_frame_is_accepted_only_through_its_hosted_identity() {
    let mut hosted = FakeReader::popup();
    hosted.thread_process[0].2 = FRAME_HOST_PID;
    hosted.hosted = Some(TARGET_PID);
    hosted.instance_checks = vec![true, true, true];

    assert_eq!(verdict(&mut hosted), KeyboardOwnerState::Verified);
    assert_eq!(
        hosted.instance_calls,
        [FRAME_HOST_PID, TARGET_PID, TARGET_PID]
    );

    let mut windowed = FakeReader::popup();
    windowed.thread_process[0].2 = FRAME_HOST_PID;

    assert_eq!(
        verdict(&mut windowed),
        KeyboardOwnerState::ForeignForeground
    );
}
