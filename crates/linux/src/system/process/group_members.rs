//! Whether a process group still has a member that a signal can stop. A zombie leader keeps the group id taken,
//! so `kill(-group, 0)` succeeds while it is unreaped; this read counts only members that still run.

const RECORDS_BYTES: usize = 4096;
const STAT_BYTES: usize = 1024;
const PATH_BYTES: usize = 32;
const RECORD_LENGTH_AT: usize = 16;
const NAME_AT: usize = 19;
const STAT_SUFFIX: &[u8] = b"/stat\0";

/// Whether a process of `group` runs, not counting zombies. It makes raw system calls on stack buffers only, so
/// the interrupt handler may call it. A `/proc` that cannot be listed counts as a running member.
pub(super) fn group_has_running_member(group: i32) -> bool {
    let directory = unsafe {
        libc::open(
            c"/proc".as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if directory < 0 {
        return true;
    }
    let found = scan(directory, group);
    unsafe { libc::close(directory) };
    found
}

fn scan(directory: i32, group: i32) -> bool {
    let mut records = [0u8; RECORDS_BYTES];
    loop {
        let filled = unsafe {
            libc::syscall(
                libc::SYS_getdents64,
                directory,
                records.as_mut_ptr(),
                records.len(),
            )
        };
        let Ok(filled) = usize::try_from(filled) else {
            return true;
        };
        if filled == 0 {
            return false;
        }
        let mut offset = 0;
        while offset < filled {
            let Some(length) = records
                .get(offset + RECORD_LENGTH_AT..offset + RECORD_LENGTH_AT + 2)
                .and_then(|bytes| <[u8; 2]>::try_from(bytes).ok())
                .map(|bytes| usize::from(u16::from_ne_bytes(bytes)))
                .filter(|length| *length > NAME_AT)
            else {
                return true;
            };
            let Some(name) = records.get(offset + NAME_AT..offset + length) else {
                return true;
            };
            if member_runs(directory, name, group) {
                return true;
            }
            offset += length;
        }
    }
}

fn member_runs(directory: i32, name: &[u8], group: i32) -> bool {
    let digits = name.split(|byte| *byte == 0).next().unwrap_or_default();
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return false;
    }
    let mut path = [0u8; PATH_BYTES];
    let Some(stat_path) = path.get_mut(..digits.len() + STAT_SUFFIX.len()) else {
        return false;
    };
    let (number, suffix) = stat_path.split_at_mut(digits.len());
    number.copy_from_slice(digits);
    suffix.copy_from_slice(STAT_SUFFIX);
    let file = unsafe {
        libc::openat(
            directory,
            path.as_ptr().cast(),
            libc::O_RDONLY | libc::O_CLOEXEC,
        )
    };
    if file < 0 {
        return false;
    }
    let mut stat = [0u8; STAT_BYTES];
    let read = unsafe { libc::read(file, stat.as_mut_ptr().cast(), stat.len()) };
    unsafe { libc::close(file) };
    usize::try_from(read)
        .ok()
        .and_then(|read| stat.get(..read))
        .is_some_and(|text| runs_in_group(text, group))
}

/// Reads `pid (comm) state parent group ...`. The command name may hold spaces and parentheses, so the fields
/// are counted from the last closing parenthesis.
fn runs_in_group(stat: &[u8], group: i32) -> bool {
    let Some(close) = stat.iter().rposition(|byte| *byte == b')') else {
        return false;
    };
    let mut fields = stat[close + 1..]
        .split(|byte| *byte == b' ')
        .filter(|field| !field.is_empty());
    let (Some(state), Some(_parent), Some(process_group)) =
        (fields.next(), fields.next(), fields.next())
    else {
        return false;
    };
    !matches!(state, b"Z" | b"X" | b"x")
        && std::str::from_utf8(process_group)
            .ok()
            .and_then(|text| text.parse::<i32>().ok())
            == Some(group)
}

#[cfg(test)]
#[path = "group_members_tests.rs"]
mod tests;
