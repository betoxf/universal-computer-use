use std::fs::File;
use std::io::{ErrorKind, Write};
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{FileType, OFlags, fcntl_getfl, fstat, open};
use rustix::io::Errno;

use super::owner_request::MAX_TRANSFERS;
use super::owner_serve::Lost;

/// How long one transfer may take to reach its reader before it is dropped.
pub(crate) const SEND_BUDGET: Duration = Duration::from_secs(10);
const IDLE_WAIT: Duration = Duration::from_secs(60);

/// One target's bytes on their way into one reader's descriptor. The bytes are
/// shared with the owner, so a transfer holds a count and never a copy.
struct Outgoing {
    file: File,
    bytes: Arc<[u8]>,
    written: usize,
    until: Instant,
}

impl Outgoing {
    /// Writes what the pipe takes now. `false` means the transfer is done,
    /// failed or past its deadline, and its descriptor closes.
    fn advance(&mut self, now: Instant) -> bool {
        if now >= self.until {
            return false;
        }
        while self.written < self.bytes.len() {
            match self.file.write(&self.bytes[self.written..]) {
                Ok(0) => return false,
                Ok(count) => self.written += count,
                Err(error) if error.kind() == ErrorKind::WouldBlock => return true,
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(_) => return false,
            }
        }
        false
    }
}

/// The transfers the owner has in flight, at most `MAX_TRANSFERS` of them, the
/// same cap the X11 owner keeps for its INCR transfers.
#[derive(Default)]
pub(crate) struct Sends {
    active: Vec<Outgoing>,
}

impl Sends {
    /// Starts writing `bytes` into `fd`. A descriptor offered while the set is
    /// full, or one that cannot be made non-blocking, is closed at once.
    pub(crate) fn admit(&mut self, fd: OwnedFd, bytes: Arc<[u8]>, now: Instant) -> bool {
        if self.active.len() >= MAX_TRANSFERS {
            return false;
        }
        let Some(file) = non_blocking(fd) else {
            return false;
        };
        self.active.push(Outgoing {
            file,
            bytes,
            written: 0,
            until: now + SEND_BUDGET,
        });
        true
    }

    /// Advances every transfer, dropping the finished and the expired ones.
    pub(crate) fn advance(&mut self, now: Instant) {
        self.active.retain_mut(|outgoing| outgoing.advance(now));
    }

    /// Waits until the connection has input, a reader can take more, or the
    /// soonest deadline passes. `Err` is a connection that hung up or failed.
    pub(crate) fn wait(&self, connection: BorrowedFd<'_>) -> Result<(), Lost> {
        let timeout = self.timeout(Instant::now());
        let mut fds = Vec::with_capacity(self.active.len() + 1);
        fds.push(PollFd::new(&connection, PollFlags::IN));
        fds.extend(
            self.active
                .iter()
                .map(|outgoing| PollFd::new(&outgoing.file, PollFlags::OUT)),
        );
        let timespec = Timespec {
            tv_sec: i64::try_from(timeout.as_secs()).unwrap_or(i64::MAX),
            tv_nsec: i64::from(timeout.subsec_nanos()),
        };
        match poll(&mut fds, Some(&timespec)) {
            Ok(_) => {}
            Err(Errno::INTR) => return Ok(()),
            Err(_) => return Err(Lost),
        }
        if fds[0]
            .revents()
            .intersects(PollFlags::HUP | PollFlags::ERR | PollFlags::NVAL)
        {
            return Err(Lost);
        }
        Ok(())
    }

    fn timeout(&self, now: Instant) -> Duration {
        self.active
            .iter()
            .map(|outgoing| outgoing.until.saturating_duration_since(now))
            .min()
            .map_or(IDLE_WAIT, |soonest| soonest.min(IDLE_WAIT))
    }
}

fn non_blocking(fd: OwnedFd) -> Option<File> {
    if FileType::from_raw_mode(fstat(&fd).ok()?.st_mode) != FileType::Fifo
        || fcntl_getfl(&fd).ok()? & OFlags::ACCMODE != OFlags::WRONLY
    {
        return None;
    }
    let writer = open(
        format!("/proc/self/fd/{}", fd.as_raw_fd()),
        OFlags::WRONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )
    .ok()?;
    Some(File::from(writer))
}

#[cfg(test)]
#[path = "owner_sends_tests.rs"]
mod tests;
