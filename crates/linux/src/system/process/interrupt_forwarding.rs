use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use agent_desktop_core::AdapterError;

use super::group_members::group_has_running_member;

const SLOTS: usize = 64;
const FORWARDED_SIGNALS: [i32; 3] = [libc::SIGHUP, libc::SIGINT, libc::SIGTERM];
const GRACE_POLLS: u32 = 40;
const RESERVED: i32 = -1;
const BINDING_POLLS: u32 = 100;
const GRACE_POLL: libc::timespec = libc::timespec {
    tv_sec: 0,
    tv_nsec: 50_000_000,
};
const BINDING_POLL: libc::timespec = libc::timespec {
    tv_sec: 0,
    tv_nsec: 10_000_000,
};
const IN_FLIGHT_POLL: std::time::Duration = std::time::Duration::from_millis(1);

static GROUPS: [AtomicI32; SLOTS] = [const { AtomicI32::new(0) }; SLOTS];
static HANDLERS_IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
static PREVIOUS_HANDLER: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
static PREVIOUS_FLAGS: [AtomicI32; 3] = [const { AtomicI32::new(0) }; 3];
static REGISTRY: Mutex<Registry> = Mutex::new(Registry {
    active: 0,
    previous: [None; 3],
});

struct Registry {
    active: usize,
    previous: [Option<libc::sigaction>; 3],
}

pub(super) struct ActiveGroup {
    slot: usize,
}

impl ActiveGroup {
    pub(super) fn reserve() -> Result<Self, AdapterError> {
        let mut registry = REGISTRY.lock().unwrap_or_else(PoisonError::into_inner);
        let slot = GROUPS
            .iter()
            .position(|held| {
                held.compare_exchange(0, RESERVED, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
            })
            .ok_or_else(|| AdapterError::internal("Too many commands run at the same time"))?;
        if registry.active == 0 {
            install(&mut registry);
        }
        registry.active += 1;
        Ok(Self { slot })
    }

    pub(super) fn bind(&self, group: i32) {
        GROUPS[self.slot].store(group, Ordering::SeqCst);
    }

    /// Takes the group out of the set the interrupt handler signals and waits for every handler that may have
    /// read it to finish, so the caller may reap the leader without a later signal reaching a reused group id.
    pub(super) fn release(&self) {
        GROUPS[self.slot].store(0, Ordering::SeqCst);
        while HANDLERS_IN_FLIGHT.load(Ordering::SeqCst) != 0 {
            std::thread::sleep(IN_FLIGHT_POLL);
        }
    }
}

impl Drop for ActiveGroup {
    fn drop(&mut self) {
        let mut registry = REGISTRY.lock().unwrap_or_else(PoisonError::into_inner);
        GROUPS[self.slot].store(0, Ordering::SeqCst);
        registry.active -= 1;
        if registry.active == 0 {
            restore(&mut registry);
        }
    }
}

pub(super) struct BlockedSignals {
    previous: libc::sigset_t,
}

impl BlockedSignals {
    pub(super) fn block() -> Self {
        let mut forwarded: libc::sigset_t = unsafe { std::mem::zeroed() };
        let mut previous: libc::sigset_t = unsafe { std::mem::zeroed() };
        unsafe { libc::sigemptyset(&mut forwarded) };
        for signal in FORWARDED_SIGNALS {
            unsafe { libc::sigaddset(&mut forwarded, signal) };
        }
        unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &forwarded, &mut previous) };
        Self { previous }
    }
}

impl Drop for BlockedSignals {
    fn drop(&mut self) {
        unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, &self.previous, std::ptr::null_mut()) };
    }
}

fn install(registry: &mut Registry) {
    for (index, signal) in FORWARDED_SIGNALS.into_iter().enumerate() {
        let mut previous: libc::sigaction = unsafe { std::mem::zeroed() };
        unsafe { libc::sigaction(signal, std::ptr::null(), &mut previous) };
        if previous.sa_sigaction == libc::SIG_IGN {
            registry.previous[index] = None;
            continue;
        }
        PREVIOUS_HANDLER[index].store(previous.sa_sigaction, Ordering::SeqCst);
        PREVIOUS_FLAGS[index].store(previous.sa_flags, Ordering::SeqCst);
        let mut forwarding: libc::sigaction = unsafe { std::mem::zeroed() };
        forwarding.sa_sigaction = forward_address();
        forwarding.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART;
        unsafe { libc::sigemptyset(&mut forwarding.sa_mask) };
        unsafe { libc::sigaction(signal, &forwarding, std::ptr::null_mut()) };
        registry.previous[index] = Some(previous);
    }
}

fn restore(registry: &mut Registry) {
    for (index, signal) in FORWARDED_SIGNALS.into_iter().enumerate() {
        let Some(previous) = registry.previous[index].take() else {
            continue;
        };
        let mut current: libc::sigaction = unsafe { std::mem::zeroed() };
        unsafe { libc::sigaction(signal, std::ptr::null(), &mut current) };
        if current.sa_sigaction == forward_address() {
            unsafe { libc::sigaction(signal, &previous, std::ptr::null_mut()) };
        }
    }
}

fn forward_address() -> usize {
    forward as extern "C" fn(i32, *mut libc::siginfo_t, *mut libc::c_void) as usize
}

extern "C" fn forward(signal: i32, info: *mut libc::siginfo_t, context: *mut libc::c_void) {
    HANDLERS_IN_FLIGHT.fetch_add(1, Ordering::SeqCst);
    stop_all_groups();
    HANDLERS_IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
    let index = FORWARDED_SIGNALS
        .iter()
        .position(|forwarded| *forwarded == signal);
    let previous = index.map_or(libc::SIG_DFL, |at| {
        PREVIOUS_HANDLER[at].load(Ordering::SeqCst)
    });
    let flags = index.map_or(0, |at| PREVIOUS_FLAGS[at].load(Ordering::SeqCst));
    if previous == libc::SIG_DFL {
        unsafe {
            libc::signal(signal, libc::SIG_DFL);
            libc::raise(signal);
        }
    } else if flags & libc::SA_SIGINFO != 0 {
        let chained: extern "C" fn(i32, *mut libc::siginfo_t, *mut libc::c_void) =
            unsafe { std::mem::transmute(previous) };
        chained(signal, info, context);
    } else {
        let chained: extern "C" fn(i32) = unsafe { std::mem::transmute(previous) };
        chained(signal);
    }
}

fn stop_all_groups() {
    for _ in 0..BINDING_POLLS {
        if GROUPS.iter().all(|held| held.load(Ordering::SeqCst) >= 0) {
            break;
        }
        unsafe { libc::nanosleep(&BINDING_POLL, std::ptr::null_mut()) };
    }
    for_each_group(|group| {
        unsafe { libc::kill(-group, libc::SIGTERM) };
    });
    for _ in 0..GRACE_POLLS {
        let mut alive = false;
        for_each_group(|group| {
            alive |= group_has_running_member(group);
        });
        if !alive {
            return;
        }
        unsafe { libc::nanosleep(&GRACE_POLL, std::ptr::null_mut()) };
    }
    for_each_group(|group| {
        unsafe { libc::kill(-group, libc::SIGKILL) };
    });
}

fn for_each_group(mut act: impl FnMut(i32)) {
    for held in &GROUPS {
        let group = held.load(Ordering::SeqCst);
        if group > 0 {
            act(group);
        }
    }
}

#[cfg(test)]
#[path = "interrupt_forwarding_tests.rs"]
mod tests;
