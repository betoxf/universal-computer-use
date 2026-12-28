use agent_desktop_core::{AdapterError, ProcessId};

use super::process_identity;

/// `ERROR_NO_MORE_FILES`: the code `Process32FirstW` and `Process32NextW` set
/// when the table has no further row. It is the only code that ends a pass
/// normally.
pub(crate) const ERROR_NO_MORE_FILES: u32 = 18;

/// `ERROR_BAD_LENGTH`: the code ToolHelp reports when a process exits while
/// the table is read. The documented answer is to read the table again.
pub(crate) const ERROR_BAD_LENGTH: u32 = 24;

/// How many passes one read makes before it gives up.
pub(crate) const READ_ATTEMPTS: usize = 4;

/// What the ToolHelp walk reported at one step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReadEvent {
    Row,
    End(u32),
}

/// Where one pass over the table stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReadState {
    Reading,
    Complete,
    Truncated(u32),
}

impl ReadState {
    pub(crate) fn advance(self, event: ReadEvent) -> Self {
        match (self, event) {
            (Self::Reading, ReadEvent::Row) => Self::Reading,
            (Self::Reading, ReadEvent::End(ERROR_NO_MORE_FILES)) => Self::Complete,
            (Self::Reading, ReadEvent::End(code)) => Self::Truncated(code),
            (ended, _) => ended,
        }
    }
}

/// How one pass ended. A failed snapshot call never reaches the walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PassEnd {
    Complete,
    Truncated(u32),
    SnapshotFailed(u32),
}

/// Whether a pass that ended this way is worth reading again.
pub(crate) fn is_retryable(end: PassEnd) -> bool {
    match end {
        PassEnd::Complete => false,
        PassEnd::Truncated(_) => true,
        PassEnd::SnapshotFailed(code) => code == ERROR_BAD_LENGTH,
    }
}

/// The verdict of a whole read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReadVerdict<T> {
    Table(T),
    Failed { end: PassEnd, attempts: usize },
}

/// Reads passes until one is complete, a pass fails in a way a retry cannot
/// fix, or the attempts run out. A truncated table is never a result.
pub(crate) fn read_until_complete<T>(mut pass: impl FnMut() -> (PassEnd, T)) -> ReadVerdict<T> {
    let mut attempts = 0;
    loop {
        attempts += 1;
        let (end, table) = pass();
        if end == PassEnd::Complete {
            return ReadVerdict::Table(table);
        }
        if !is_retryable(end) || attempts == READ_ATTEMPTS {
            return ReadVerdict::Failed { end, attempts };
        }
    }
}

/// A process table row: the pid, its parent and its image name.
///
/// `list_apps` joins the window inventory's owning processes with this table
/// so the two inventories corroborate each other on `process_instance`.
#[derive(Debug, Clone)]
pub(crate) struct ProcessRow {
    pub(crate) pid: ProcessId,
    pub(crate) parent: ProcessId,
    pub(crate) name: String,
}

/// Reads every running process's row from the ToolHelp table.
///
/// A pass that ends on anything but `ERROR_NO_MORE_FILES` is a truncated
/// table, and a truncated table is never returned: it is read again, and a
/// read that never completes is an error that names the Win32 code.
pub(crate) fn process_snapshot() -> Result<Vec<ProcessRow>, AdapterError> {
    match read_until_complete(read_pass) {
        ReadVerdict::Table(rows) => Ok(rows),
        ReadVerdict::Failed { end, attempts } => Err(AdapterError::internal(format!(
            "The process table could not be read completely: {} after {attempts} attempts",
            match end {
                PassEnd::Complete => "complete".to_string(),
                PassEnd::Truncated(code) => format!("the walk stopped on Win32 error {code}"),
                PassEnd::SnapshotFailed(code) =>
                    format!("CreateToolhelp32Snapshot failed with Win32 error {code}"),
            }
        ))),
    }
}

/// The image name of the process at `pid`, from a complete table read.
pub(crate) fn live_image_name(pid: ProcessId) -> Option<String> {
    process_snapshot()
        .ok()?
        .into_iter()
        .find(|row| row.pid == pid)
        .map(|row| row.name)
}

pub(crate) fn image_name_if_current(
    name: Option<&str>,
    created_ticks: Option<u64>,
    captured_at_ticks: u64,
) -> Option<String> {
    let name = name?;
    (created_ticks? <= captured_at_ticks).then(|| name.to_string())
}

#[cfg(target_os = "windows")]
fn read_pass() -> (PassEnd, Vec<ProcessRow>) {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return (
            PassEnd::SnapshotFailed(unsafe { GetLastError() }),
            Vec::new(),
        );
    }
    let mut rows = Vec::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut state = ReadState::Reading;
    let mut more = unsafe { Process32FirstW(snapshot, &mut entry) };
    while state == ReadState::Reading {
        if more == 0 {
            state = state.advance(ReadEvent::End(unsafe { GetLastError() }));
            break;
        }
        state = state.advance(ReadEvent::Row);
        rows.push(ProcessRow {
            pid: ProcessId::from(entry.th32ProcessID),
            parent: ProcessId::from(entry.th32ParentProcessID),
            name: process_identity::wide_buffer_to_string(&entry.szExeFile),
        });
        more = unsafe { Process32NextW(snapshot, &mut entry) };
    }
    unsafe { CloseHandle(snapshot) };
    let end = match state {
        ReadState::Truncated(code) => PassEnd::Truncated(code),
        ReadState::Complete | ReadState::Reading => PassEnd::Complete,
    };
    (end, rows)
}

#[cfg(not(target_os = "windows"))]
fn read_pass() -> (PassEnd, Vec<ProcessRow>) {
    (PassEnd::Complete, Vec::new())
}

#[cfg(test)]
#[path = "process_table_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "process_table_read_tests.rs"]
mod read_tests;
