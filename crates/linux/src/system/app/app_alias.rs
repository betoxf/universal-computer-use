use crate::system::launch::desktop_entry::parse;
use crate::system::launch::desktop_exec::{ExecContext, expand};
use crate::system::launch::desktop_lookup::{
    DesktopStamp, IndexedEntry, current_dirs, find, read_all, stamps,
};
use crate::system::process::executable_identity::{ExecutableIdentity, Naming};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

/// The desktop entries of the machine, as the names each executable goes by.
pub(crate) struct AliasIndex {
    entries: Vec<IndexedEntry>,
}

impl AliasIndex {
    pub(in crate::system) fn build(files: &[(String, String)], dirs: &[PathBuf]) -> Self {
        let desktops = current_desktops();
        let desktops: Vec<&str> = desktops
            .split(':')
            .filter(|name| !name.is_empty())
            .collect();
        let entries = files
            .iter()
            .filter_map(|(id, text)| parse(id, text))
            .filter(|entry| entry.traits.shown_in(&desktops))
            .map(|entry| {
                let argv = entry
                    .exec
                    .as_deref()
                    .map(|exec| {
                        let file =
                            find(&entry.id, dirs).map(|file| file.to_string_lossy().into_owned());
                        if exec.contains("%k") && file.is_none() {
                            return Vec::new();
                        }
                        expand(
                            exec,
                            &ExecContext {
                                arguments: &[],
                                icon: entry.icon.as_deref(),
                                name: &entry.name,
                                file: file.as_deref(),
                            },
                        )
                    })
                    .unwrap_or_default();
                IndexedEntry {
                    id: entry.id,
                    name: entry.name,
                    argv,
                }
            })
            .collect();
        Self { entries }
    }

    /// The `Name` of every shown entry that names the verified process. Two
    /// applications may share a name; core reports that as ambiguous.
    pub(crate) fn names_for(&self, actual: &ExecutableIdentity) -> Vec<String> {
        self.naming(actual)
            .into_iter()
            .map(|entry| entry.name.clone())
            .collect()
    }

    /// The id of every shown entry that names the verified process.
    pub(crate) fn ids_for(&self, actual: &ExecutableIdentity) -> Vec<String> {
        self.naming(actual)
            .into_iter()
            .map(|entry| entry.id.clone())
            .collect()
    }

    fn naming<'a>(&'a self, actual: &ExecutableIdentity) -> Vec<&'a IndexedEntry> {
        let path = crate::system::launch::launch_target::Search::from_env().path_dirs;
        let named: Vec<(Naming, &IndexedEntry)> = self
            .entries
            .iter()
            .filter_map(|entry| {
                let wanted = ExecutableIdentity::requested(&entry.argv, &path)?;
                Some((wanted.naming(actual)?, entry))
            })
            .collect();
        let best = named.iter().map(|(naming, _)| *naming).max_by_key(rank);
        let kept: Vec<&IndexedEntry> = named
            .iter()
            .filter(|(naming, _)| Some(*naming) == best)
            .map(|(_, entry)| *entry)
            .collect();
        let one_command = kept.windows(2).all(|pair| pair[0].argv == pair[1].argv);
        if one_command { kept } else { Vec::new() }
    }

    /// The id of every entry whose `Name` equals `name`, ignoring case.
    pub(crate) fn ids_named(&self, name: &str) -> Vec<String> {
        self.entries
            .iter()
            .filter(|entry| entry.name.eq_ignore_ascii_case(name))
            .map(|entry| entry.id.clone())
            .collect()
    }
}

fn rank(naming: &Naming) -> usize {
    match naming {
        Naming::Launcher => 0,
        Naming::Exact(arguments) => 1 + arguments,
    }
}

/// The desktops the user is in, which decide the entries `OnlyShowIn` and
/// `NotShowIn` show; the cache rebuilds the index when they change.
pub(crate) fn current_desktops() -> String {
    std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default()
}

static CACHE: AliasCache = AliasCache::new();

/// The index of the entries the process environment names.
pub(crate) fn current_index() -> Arc<AliasIndex> {
    CACHE.index(&current_dirs())
}

type Stamps = Vec<DesktopStamp>;
type ContentHashes = Vec<(PathBuf, Option<u64>)>;
type CacheEntry = (Stamps, String, ContentHashes, Arc<AliasIndex>);

/// An index that is rebuilt only when a directory it was read from changes.
pub(crate) struct AliasCache {
    state: Mutex<Option<CacheEntry>>,
}

impl AliasCache {
    pub(crate) const fn new() -> Self {
        Self {
            state: Mutex::new(None),
        }
    }

    pub(crate) fn index(&self, dirs: &[PathBuf]) -> Arc<AliasIndex> {
        self.index_at(dirs, SystemTime::now())
    }

    fn index_at(&self, dirs: &[PathBuf], built_at: SystemTime) -> Arc<AliasIndex> {
        let now = stamps(dirs);
        let desktops = super::app_alias::current_desktops();
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((seen, seen_desktops, hashes, index)) = state.as_ref()
            && *seen == now
            && *seen_desktops == desktops
            && hashes_match(hashes)
        {
            return Arc::clone(index);
        }
        let cutoff = built_at.checked_sub(Duration::from_millis(100));
        let hashes = content_hashes(&now, cutoff);
        let index = Arc::new(AliasIndex::build(&read_all(dirs), dirs));
        *state = Some((now, desktops, hashes, Arc::clone(&index)));
        index
    }
}

fn content_hashes(stamps: &[DesktopStamp], cutoff: Option<SystemTime>) -> ContentHashes {
    stamps
        .iter()
        .filter(|stamp| stamp.is_desktop_file())
        .filter(|stamp| !cutoff.is_some_and(|cutoff| stamp.is_older_than(cutoff)))
        .map(|stamp| (stamp.path().clone(), hash_file(stamp.path())))
        .collect()
}

fn hashes_match(hashes: &ContentHashes) -> bool {
    hashes
        .iter()
        .all(|(path, expected)| expected.is_some() && hash_file(path) == *expected)
}

fn hash_file(path: &Path) -> Option<u64> {
    let bytes = std::fs::read(path).ok()?;
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    Some(hasher.finish())
}

#[cfg(test)]
#[path = "app_alias_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "alias_cache_tests.rs"]
mod alias_cache_tests;
