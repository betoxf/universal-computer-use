use std::fs::File;
use std::io::Read;
use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use std::path::Path;

use agent_desktop_core::{
    AdapterError, ClipboardContent, ClipboardFormat, Deadline, MAX_PNG_INPUT_BYTES,
};
use rustix::event::PollFlags;

use super::data_control::{Session, marker_window, wait_for};
use super::x11_read::{Converted, Fault, Requestor, fault_error, read_with};
use super::x11_requestor::SelectionServer;

const READ_CHUNK: usize = 64 * 1024;

pub(crate) struct DataControlRequestor {
    session: Session,
}

fn protocol(message: &str) -> Fault {
    Fault::Protocol(message.to_owned())
}

fn pipe() -> Result<(OwnedFd, OwnedFd), Fault> {
    let mut fds = [0_i32; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 {
        return Err(protocol("The clipboard transfer pipe could not be made"));
    }
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

fn drain(read_end: OwnedFd, deadline: Deadline) -> Result<Vec<u8>, Fault> {
    let mut file = File::from(read_end);
    let mut bytes = Vec::new();
    let mut chunk = vec![0_u8; READ_CHUNK];
    loop {
        match file.read(&mut chunk) {
            Ok(0) => return Ok(bytes),
            Ok(read) => {
                if bytes.len() + read > MAX_PNG_INPUT_BYTES {
                    return Err(Fault::OverCap);
                }
                bytes.extend_from_slice(&chunk[..read]);
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if !wait_for(file.as_fd(), PollFlags::IN, deadline) {
                    return Err(Fault::Timeout);
                }
            }
            Err(error) => return Err(Fault::Protocol(error.to_string())),
        }
    }
}

impl DataControlRequestor {
    pub(crate) fn connect(path: &Path, deadline: Deadline) -> Result<Self, Fault> {
        Session::connect(path, deadline)
            .map(|session| Self { session })
            .ok_or_else(|| protocol("The compositor does not offer data-control"))
    }

    pub(crate) fn holder(&self) -> Option<u32> {
        self.session
            .held_formats()
            .map(|formats| marker_window(&formats).unwrap_or(0))
    }
}

impl Requestor for DataControlRequestor {
    fn offered(&mut self, _deadline: Deadline) -> Result<Option<Vec<String>>, Fault> {
        Ok(self.session.held_formats())
    }

    fn request(&mut self, target: &str, deadline: Deadline) -> Result<Converted, Fault> {
        let offered = self.session.held_formats().unwrap_or_default();
        if !offered.iter().any(|name| name == target) {
            return Ok(Converted::Refused);
        }
        let (read_end, write_end) = pipe()?;
        self.session
            .request(target, write_end.as_fd())
            .ok_or_else(|| protocol("The compositor connection broke"))?;
        drop(write_end);
        drain(read_end, deadline).map(Converted::Value)
    }

    fn next_chunk(&mut self, _deadline: Deadline) -> Result<Vec<u8>, Fault> {
        Ok(Vec::new())
    }

    fn owner_pid(&mut self) -> Option<u32> {
        None
    }
}

pub(crate) struct DataControlServer;

fn connected(display: &str, deadline: Deadline) -> Result<DataControlRequestor, Fault> {
    DataControlRequestor::connect(Path::new(display), deadline)
}

impl SelectionServer for DataControlServer {
    fn owner(&self, display: &str, deadline: Deadline) -> Result<Option<u32>, Fault> {
        Ok(connected(display, deadline)?.holder())
    }

    fn targets(&self, display: &str, deadline: Deadline) -> Result<Vec<String>, Fault> {
        Ok(connected(display, deadline)?
            .offered(deadline)?
            .unwrap_or_default())
    }

    fn bytes(
        &self,
        display: &str,
        target: &str,
        deadline: Deadline,
    ) -> Result<Option<Vec<u8>>, Fault> {
        let mut requestor = connected(display, deadline)?;
        match requestor.request(target, deadline)? {
            Converted::Value(bytes) => Ok(Some(bytes)),
            Converted::Refused | Converted::Incr => Ok(None),
        }
    }

    fn release(&self, display: &str, deadline: Deadline) -> Result<(), Fault> {
        let mut requestor = connected(display, deadline)?;
        requestor.session.set_selection(None);
        requestor
            .session
            .settle(deadline)
            .ok_or(Fault::MutationUnconfirmed)
    }
}

pub(crate) fn read_data_control(
    path: &str,
    format: ClipboardFormat,
    deadline: Deadline,
) -> Result<Option<ClipboardContent>, AdapterError> {
    let mut requestor = connected(path, deadline).map_err(|fault| fault_error(fault, None))?;
    read_with(&mut requestor, format, deadline)
}
