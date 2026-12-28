use std::time::{Duration, Instant};

use super::*;
use crate::input::clipboard::test_support::test_nonce;

fn refuse_signals() {
    use libc::{sock_filter, sock_fprog};

    fn instruction(code: u32, jt: u8, jf: u8, k: u32) -> sock_filter {
        sock_filter {
            code: code as u16,
            jt,
            jf,
            k,
        }
    }

    let mut filter = [
        instruction(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, 0, 0, 0),
        instruction(
            libc::BPF_JMP | libc::BPF_JEQ,
            0,
            1,
            libc::SYS_pidfd_send_signal as u32,
        ),
        instruction(
            libc::BPF_RET,
            0,
            0,
            libc::SECCOMP_RET_ERRNO | libc::EPERM as u32,
        ),
        instruction(libc::BPF_RET, 0, 0, libc::SECCOMP_RET_ALLOW),
    ];
    let program = sock_fprog {
        len: filter.len() as u16,
        filter: filter.as_mut_ptr(),
    };
    assert_eq!(
        unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) },
        0
    );
    assert_eq!(
        unsafe { libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &program) },
        0
    );
}

fn term_ignoring_owner() -> Child {
    let child = Command::new("sh")
        .args(["-c", "trap '' TERM; exec sleep 30"])
        .spawn()
        .expect("an owner that ignores TERM");
    let comm = format!("/proc/{}/comm", child.id());
    let started = Instant::now();
    while !fs::read_to_string(&comm).is_ok_and(|name| name.trim() == "sleep") {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the owner never started ignoring TERM"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    child
}

fn clear_keeps_the_record_of(mut owner: Child, world: &World) {
    let ticks = start_ticks_of(owner.id()).expect("start time");
    write_record(world, owner.id(), ticks, &test_nonce());
    let server = FakeServer::new(&[None], &[]);
    let cleared = run_clear(world, &server);
    let names = world.record_names();
    let survived = alive(owner.id());
    terminate(Some(owner.id()));
    let _ = owner.wait();
    cleared.expect("the selection was released");
    assert!(survived, "the owner outlived the clear");
    assert_eq!(
        names.len(),
        1,
        "an owner that still runs keeps its record: {names:?}"
    );
}

#[test]
fn a_clear_keeps_the_record_of_an_owner_that_outlives_its_signal() {
    let world = World::new("retire-outlives");
    clear_keeps_the_record_of(term_ignoring_owner(), &world);
}

#[test]
fn a_clear_keeps_the_record_of_an_owner_it_could_not_signal() {
    if super::reaper_tests::isolated(
        concat!(
            module_path!(),
            "::a_clear_keeps_the_record_of_an_owner_it_could_not_signal"
        )
        .trim_start_matches("agent_desktop_linux::"),
    ) {
        return;
    }
    let world = World::new("retire-refused");
    let owner = sleeper();
    refuse_signals();
    clear_keeps_the_record_of(owner, &world);
}
