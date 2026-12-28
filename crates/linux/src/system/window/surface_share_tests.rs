use std::cell::Cell;

use super::*;
use crate::system::window::native_correlation::NativeCorrelation;
use crate::system::window::native_correlation::fixture::{Shape, frame as listed};

fn read_of(client: u32) -> Read {
    Some((
        listed(1, "Doc", Shape::Shown, false),
        SurfaceState::for_test(NativeCorrelation::UniqueBijection(client)),
    ))
}

fn frame(path: &str) -> FrameKey {
    (":1.1".to_owned(), path.to_owned(), 1)
}

fn client_of(read: Read) -> Option<u32> {
    read.and_then(|(_, state)| state.unique_client())
}

fn counted(reads: &Cell<u32>) -> impl Fn() -> Result<Read, AdapterError> + '_ {
    move || {
        reads.set(reads.get() + 1);
        Ok(read_of(reads.get()))
    }
}

#[test]
fn two_uses_in_one_scope_read_the_frame_once() {
    let reads = Cell::new(0);
    let _scope = SurfaceScope::open();
    let first = through(frame("/a"), counted(&reads)).expect("read");
    let second = through(frame("/a"), counted(&reads)).expect("shared");
    assert_eq!(reads.get(), 1);
    assert_eq!((client_of(first), client_of(second)), (Some(1), Some(1)));
}

#[test]
fn a_second_command_reads_fresh_and_sees_a_window_that_moved_between_the_commands() {
    let reads = Cell::new(0);
    {
        let _scope = SurfaceScope::open();
        let first = through(frame("/a"), counted(&reads)).expect("read");
        assert_eq!(client_of(first), Some(1));
    }
    assert_eq!(reads.get(), 1);
    {
        let _scope = SurfaceScope::open();
        let second = through(frame("/a"), counted(&reads)).expect("read");
        assert_eq!(client_of(second), Some(2));
    }
    assert_eq!(reads.get(), 2);
}

#[test]
fn another_frame_and_a_forgotten_read_are_read_again_inside_the_scope() {
    let reads = Cell::new(0);
    let _scope = SurfaceScope::open();
    through(frame("/a"), counted(&reads)).expect("read");
    through(frame("/b"), counted(&reads)).expect("read");
    assert_eq!(reads.get(), 2);
    forget_shared();
    through(frame("/b"), counted(&reads)).expect("read");
    assert_eq!(reads.get(), 3);
}

#[test]
fn a_scope_opened_inside_a_scope_does_not_end_the_outer_one() {
    let reads = Cell::new(0);
    let _outer = SurfaceScope::open();
    through(frame("/a"), counted(&reads)).expect("read");
    drop(SurfaceScope::open());
    through(frame("/a"), counted(&reads)).expect("shared");
    assert_eq!(reads.get(), 1);
}

#[test]
fn a_failed_read_is_not_shared() {
    let reads = Cell::new(0);
    let _scope = SurfaceScope::open();
    let failed = through(frame("/a"), || Err(AdapterError::internal("no bus")));
    assert!(failed.is_err());
    through(frame("/a"), counted(&reads)).expect("read");
    assert_eq!(reads.get(), 1);
}

#[test]
fn outside_a_scope_every_use_reads_fresh() {
    let reads = Cell::new(0);
    through(frame("/a"), counted(&reads)).expect("read");
    through(frame("/a"), counted(&reads)).expect("read");
    assert_eq!(reads.get(), 2);
}

#[test]
fn a_read_remembered_after_a_write_answers_the_reads_that_follow_it() {
    let reads = Cell::new(0);
    let _scope = SurfaceScope::open();
    through(frame("/a"), counted(&reads)).expect("read");
    forget_shared();
    let element = AtspiElement::new(":1.1", "/a", 1);
    remember_surface(&element, read_of(9));
    let after = through(frame("/a"), counted(&reads)).expect("remembered");
    assert_eq!(reads.get(), 1);
    assert_eq!(client_of(after), Some(9));
}

#[test]
fn a_pinned_epoch_survives_the_reads_a_write_drops_and_none_clears_it() {
    use crate::tree::placement::transform::Transform;
    let epoch = Transform::at_for_test(
        8,
        (10, 10),
        crate::tree::placement::transform::Space::Window,
    )
    .calibration()
    .expect("calibrated")
    .epoch();
    let _scope = SurfaceScope::open();
    pin_aimed(Some(epoch));
    forget_shared();
    assert_eq!(aimed_epoch(), Some(epoch));
    pin_aimed(None);
    assert_eq!(aimed_epoch(), None);
}
