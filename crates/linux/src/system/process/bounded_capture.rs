use std::fs::File;
use std::io::Read;
use std::os::unix::fs::FileExt;
use std::os::unix::process::ExitStatusExt;
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_desktop_core::{AdapterError, ErrorCode};
use rustix::fs::{MemfdFlags, memfd_create};

use super::bounded_command::{BoundedOutput, OUTPUT_LIMIT_KIND, STDERR_TAIL_BYTES, not_started};

pub(super) const STDERR_CAP_BYTES: usize = 8 * 1024 * 1024;
pub(super) const EOF_GRACE: Duration = Duration::from_millis(250);

pub(super) struct Files {
    pub(super) stdout: File,
    pub(super) stderr: File,
    pub(super) cap: usize,
}

pub(super) enum Capture {
    Pipes {
        stdout: Option<Drain>,
        stderr: Option<Drain>,
    },
    Files(Files),
}

#[derive(Default)]
pub(super) struct StreamState {
    bytes: Vec<u8>,
    tail: Vec<u8>,
}

pub(super) struct Drain {
    pub(super) cap: usize,
    state: Arc<Mutex<StreamState>>,
    finished: Receiver<()>,
    exceeded: Arc<AtomicBool>,
}

pub(super) fn exit_code(status: ExitStatus) -> Option<i32> {
    status
        .code()
        .or_else(|| status.signal().map(|signal| 128 + signal))
}

impl Capture {
    pub(super) fn exceeded(&self) -> bool {
        match self {
            Self::Pipes { stdout, stderr } => {
                [stdout, stderr].into_iter().flatten().any(Drain::exceeded)
            }
            Self::Files(files) => files.exceeded(),
        }
    }

    pub(super) fn limit_error(&self) -> AdapterError {
        match self {
            Self::Pipes { stdout, stderr } => {
                let limit_bytes = [stdout, stderr]
                    .into_iter()
                    .flatten()
                    .find(|drain| drain.exceeded())
                    .map_or(0, |drain| drain.cap);
                limit_error(
                    limit_bytes,
                    &snapshot(stderr.as_ref(), |state| state.tail.clone()),
                    &snapshot(stdout.as_ref(), |state| state.tail.clone()),
                )
            }
            Self::Files(files) => {
                limit_error(files.cap, &files.stderr_tail(), &files.stdout_tail())
            }
        }
    }

    pub(super) fn finish(
        self,
        status: ExitStatus,
        grace: Duration,
    ) -> Result<BoundedOutput, AdapterError> {
        if grace.is_zero() {
            return Err(AdapterError::timeout("The command did not finish in time"));
        }
        if let Self::Pipes { stdout, stderr } = &self {
            for drain in [stdout, stderr].into_iter().flatten() {
                let _ = drain.finished.recv_timeout(grace);
            }
        }
        if self.exceeded() {
            return Err(self.limit_error());
        }
        let (stdout, stderr_tail) = match &self {
            Self::Pipes { stdout, stderr } => (
                snapshot(stdout.as_ref(), |state| state.bytes.clone()),
                snapshot(stderr.as_ref(), |state| state.tail.clone()),
            ),
            Self::Files(files) => (files.stdout_bytes(), files.stderr_tail()),
        };
        Ok(BoundedOutput {
            status: exit_code(status),
            stdout,
            stderr_tail,
        })
    }
}

impl Drain {
    pub(super) fn exceeded(&self) -> bool {
        self.exceeded.load(Ordering::SeqCst)
    }
}

impl Files {
    pub(super) fn new(cap: usize) -> Result<Self, AdapterError> {
        let memfd = |name: &str| {
            memfd_create(name, MemfdFlags::CLOEXEC)
                .map(File::from)
                .map_err(|error| not_started(&std::io::Error::from(error)))
        };
        Ok(Self {
            stdout: memfd("ad-bounded-stdout")?,
            stderr: memfd("ad-bounded-stderr")?,
            cap,
        })
    }

    pub(super) fn stdio(&self) -> std::io::Result<(Stdio, Stdio)> {
        Ok((
            Stdio::from(self.stdout.try_clone()?),
            Stdio::from(self.stderr.try_clone()?),
        ))
    }

    pub(super) fn exceeded(&self) -> bool {
        let over = |file: &File, cap: usize| {
            file.metadata()
                .is_ok_and(|meta| meta.len() > u64::try_from(cap).unwrap_or(u64::MAX))
        };
        over(&self.stdout, self.cap) || over(&self.stderr, STDERR_CAP_BYTES)
    }

    fn read_from(file: &File, tail_bytes: Option<usize>) -> Vec<u8> {
        let len = file.metadata().map_or(0, |meta| meta.len());
        let start = tail_bytes.map_or(0, |tail| {
            len.saturating_sub(u64::try_from(tail).unwrap_or(u64::MAX))
        });
        let mut bytes = vec![0_u8; usize::try_from(len - start).unwrap_or(0)];
        let read = file.read_at(&mut bytes, start).unwrap_or(0);
        bytes.truncate(read);
        bytes
    }

    fn stdout_bytes(&self) -> Vec<u8> {
        Self::read_from(&self.stdout, None)
    }

    fn stdout_tail(&self) -> Vec<u8> {
        Self::read_from(&self.stdout, Some(STDERR_TAIL_BYTES))
    }

    fn stderr_tail(&self) -> Vec<u8> {
        Self::read_from(&self.stderr, Some(STDERR_TAIL_BYTES))
    }
}

pub(super) fn snapshot(drain: Option<&Drain>, read: impl Fn(&StreamState) -> Vec<u8>) -> Vec<u8> {
    drain
        .and_then(|drain| drain.state.lock().ok().map(|state| read(&state)))
        .unwrap_or_default()
}

pub(super) fn limit_error(
    limit_bytes: usize,
    stderr_tail: &[u8],
    stdout_tail: &[u8],
) -> AdapterError {
    AdapterError::new(
        ErrorCode::AppUnresponsive,
        "The command output went over its cap",
    )
    .with_details(serde_json::json!({
        "kind": OUTPUT_LIMIT_KIND,
        "limit_bytes": limit_bytes,
        "stderr_tail": String::from_utf8_lossy(stderr_tail),
        "stdout_tail": String::from_utf8_lossy(stdout_tail),
    }))
}

#[derive(Clone, Copy)]
pub(super) enum StreamKind {
    Whole,
    Tail,
}

pub(super) fn start_drain<R: Read + Send + 'static>(
    mut pipe: R,
    kind: StreamKind,
    cap: usize,
) -> Drain {
    let state = Arc::new(Mutex::new(StreamState::default()));
    let exceeded = Arc::new(AtomicBool::new(false));
    let (done, finished) = mpsc::channel();
    let shared = Arc::clone(&state);
    let flag = Arc::clone(&exceeded);
    std::thread::spawn(move || {
        let mut chunk = [0_u8; 8192];
        let mut total = 0_usize;
        while let Ok(read) = pipe.read(&mut chunk) {
            if read == 0 {
                break;
            }
            total += read;
            if let Ok(mut held) = shared.lock() {
                if matches!(kind, StreamKind::Whole) && total <= cap {
                    held.bytes.extend_from_slice(&chunk[..read]);
                }
                append_tail(&mut held.tail, &chunk[..read]);
                if total > cap {
                    flag.store(true, Ordering::SeqCst);
                }
            }
        }
        let _ = done.send(());
    });
    Drain {
        cap,
        state,
        finished,
        exceeded,
    }
}

pub(super) fn append_tail(tail: &mut Vec<u8>, chunk: &[u8]) {
    tail.extend_from_slice(chunk);
    let overflow = tail.len().saturating_sub(STDERR_TAIL_BYTES);
    tail.drain(..overflow);
}
