//! Which process is at the other end of the overlay socket.

use agent_desktop_core::is_renderer_image_stem;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::net::UnixStream;

pub(super) fn peer_runs_renderer_image(stream: &UnixStream) -> bool {
    peer_pid(stream)
        .and_then(image_path_of)
        .and_then(|path| path.file_name()?.to_str().map(str::to_owned))
        .is_some_and(|name| is_renderer_image_stem(&name, "darwin"))
}

pub(super) fn image_path_of(pid: u32) -> Option<std::path::PathBuf> {
    let mut buffer = vec![0_u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let length = unsafe {
        libc::proc_pidpath(
            pid as libc::c_int,
            buffer.as_mut_ptr().cast(),
            buffer.len() as u32,
        )
    };
    if length <= 0 {
        return None;
    }
    buffer.truncate(length as usize);
    Some(std::path::PathBuf::from(std::ffi::OsString::from_vec(
        buffer,
    )))
}

pub(super) fn peer_pid(stream: &UnixStream) -> Option<u32> {
    const SOL_LOCAL: libc::c_int = 0;
    const LOCAL_PEERPID: libc::c_int = 0x002;
    let mut pid: libc::pid_t = 0;
    let mut length = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
    let status = unsafe {
        libc::getsockopt(
            std::os::fd::AsRawFd::as_raw_fd(stream),
            SOL_LOCAL,
            LOCAL_PEERPID,
            (&mut pid as *mut libc::pid_t).cast(),
            &mut length,
        )
    };
    (status == 0 && pid > 0).then_some(pid as u32)
}

#[cfg(test)]
#[path = "peer_tests.rs"]
mod tests;
