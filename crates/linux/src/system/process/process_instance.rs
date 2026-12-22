use super::foreign;

const BOOT_ID_HEX_LEN: usize = 32;
const UNKNOWN_BOOT: &str = "unknown";

/// Which run of a process id a token names. `Known` carries the whole boot id
/// and the start time. `Unknown` is a start time read without a usable boot
/// id: it proves nothing, not even against itself.
#[derive(Debug, Clone)]
pub(crate) enum ProcessInstance {
    Known { boot: String, start_time: u64 },
    Unknown { start_time: u64 },
}

impl ProcessInstance {
    pub(crate) fn from_boot(boot_id: &str, start_time: u64) -> Self {
        let boot: String = boot_id
            .trim()
            .chars()
            .filter(|c| *c != '-')
            .map(|c| c.to_ascii_lowercase())
            .collect();
        if boot.len() == BOOT_ID_HEX_LEN && boot.bytes().all(|b| b.is_ascii_hexdigit()) {
            Self::Known { boot, start_time }
        } else {
            Self::Unknown { start_time }
        }
    }

    pub(crate) fn parse(token: &str) -> Option<Self> {
        let (boot, start) = token.split_once(':')?;
        let start_time = start.parse().ok()?;
        if boot == UNKNOWN_BOOT {
            return Some(Self::Unknown { start_time });
        }
        let known = Self::from_boot(boot, start_time);
        (known.is_known() && boot.len() == BOOT_ID_HEX_LEN).then_some(known)
    }

    pub(crate) fn render(&self) -> String {
        match self {
            Self::Known { boot, start_time } => format!("{boot}:{start_time}"),
            Self::Unknown { start_time } => format!("{UNKNOWN_BOOT}:{start_time}"),
        }
    }

    pub(crate) fn is_known(&self) -> bool {
        matches!(self, Self::Known { .. })
    }

    pub(crate) fn proves_same_run_as(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Known { boot, start_time },
                Self::Known {
                    boot: other_boot,
                    start_time: other_start,
                },
            ) => boot == other_boot && start_time == other_start,
            _ => false,
        }
    }

    pub(crate) fn contradicts(&self, other: &Self) -> bool {
        let (left_start, right_start) = (self.start_time(), other.start_time());
        if left_start != right_start {
            return true;
        }
        matches!(
            (self, other),
            (Self::Known { boot, .. }, Self::Known { boot: other_boot, .. }) if boot != other_boot
        )
    }

    fn start_time(&self) -> u64 {
        match self {
            Self::Known { start_time, .. } | Self::Unknown { start_time } => *start_time,
        }
    }
}

/// Whether two tokens prove one run of one process. A token that does not
/// parse, or has an unknown boot, proves nothing. A bus token names one
/// connection, which never outlives its process, so equal bus tokens prove
/// one run and unequal ones prove two.
pub(crate) fn same_run(left: &str, right: &str) -> bool {
    if foreign::is_foreign_instance(left) || foreign::is_foreign_instance(right) {
        return left == right;
    }
    match (ProcessInstance::parse(left), ProcessInstance::parse(right)) {
        (Some(left), Some(right)) => left.proves_same_run_as(&right),
        _ => false,
    }
}

/// Whether two tokens prove the process is not the one the caller saw: start
/// times differ, both boot ids are known and differ, or a token does not parse.
/// An unknown boot id contradicts nothing, so it never ends a wait on its own.
pub(crate) fn contradicts_run(left: &str, right: &str) -> bool {
    if foreign::is_foreign_instance(left) || foreign::is_foreign_instance(right) {
        return left != right;
    }
    match (ProcessInstance::parse(left), ProcessInstance::parse(right)) {
        (Some(left), Some(right)) => left.contradicts(&right),
        _ => true,
    }
}

/// As [`same_run`] for tokens that may be absent: two absent tokens are the same.
pub(crate) fn same_run_opt(left: Option<&str>, right: Option<&str>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => same_run(left, right),
        (None, None) => true,
        _ => false,
    }
}

#[cfg(test)]
#[path = "process_instance_tests.rs"]
mod tests;
